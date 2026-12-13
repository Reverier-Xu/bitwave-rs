//! External subtitle discovery.
//!
//! mpv auto-loads some neighbouring subtitles, but not every suffixed name. An
//! external subtitle commonly carries an arbitrary tag before its extension,
//! such as `video.sc.ass` or `video.JPSC.ass`. The video name, up to its final
//! extension, must still match exactly; everything after the following dot is
//! a free-form suffix.

use std::{
  ffi::OsStr,
  path::{Path, PathBuf},
};

/// File extensions mpv can read as subtitles. Matching is case-insensitive so
/// a file named `video.ASS` is still offered.
const SUBTITLE_EXTENSIONS: &[&str] = &[
  "ass", "idx", "lrc", "mks", "pgs", "rt", "sbv", "scc", "smi", "srt", "srv3", "ssa", "sub", "sup",
  "utf", "utf-8", "utf8", "vtt", "ytt",
];

/// Finds files in the video's directory whose stem is the video stem itself
/// or the video stem followed by a dot and an arbitrary suffix.
pub fn find_matching(video: &Path) -> Vec<PathBuf> {
  let Some(video_stem) = video.file_stem() else {
    return Vec::new();
  };
  let directory = video
    .parent()
    .filter(|parent| !parent.as_os_str().is_empty())
    .unwrap_or_else(|| Path::new("."));
  let Ok(entries) = std::fs::read_dir(directory) else {
    return Vec::new();
  };

  let mut subtitles = entries
    .flatten()
    .map(|entry| entry.path())
    .filter(|path| path.is_file())
    .filter(|path| is_subtitle(path))
    .filter(|path| path != video)
    .filter(|path| {
      path
        .file_stem()
        .is_some_and(|candidate| stem_matches(video_stem, candidate))
    })
    .collect::<Vec<_>>();
  // VobSub is an `.idx`/`.sub` pair; adding both would add the same track
  // twice. Keep the index, as mpv does, and let it load its companion.
  let indexes = subtitles
    .iter()
    .filter(|path| has_extension(path, "idx"))
    .filter_map(|path| path.file_stem().map(OsStr::to_owned))
    .collect::<Vec<_>>();
  subtitles.retain(|path| {
    !(has_extension(path, "sub")
      && indexes.iter().any(|index| {
        path
          .file_stem()
          .is_some_and(|stem| stem == index.as_os_str())
      }))
  });

  // Directory order is filesystem-dependent. Sorting keeps the subtitle list
  // stable between loads and between machines.
  subtitles.sort();
  subtitles
}

/// Whether `candidate` is the video stem, or starts with the video stem and a
/// dot. Exact component matching avoids `video2.ass` matching `video`.
fn stem_matches(video_stem: &OsStr, candidate: &OsStr) -> bool {
  let (Some(video_stem), Some(candidate)) = (video_stem.to_str(), candidate.to_str()) else {
    // A non-UTF-8 name cannot be compared portably here. mpv itself expects
    // UTF-8 paths, so such a subtitle could not be added anyway.
    return false;
  };
  candidate == video_stem
    || candidate
      .strip_prefix(video_stem)
      .is_some_and(|suffix| suffix.starts_with('.'))
}

fn is_subtitle(path: &Path) -> bool {
  SUBTITLE_EXTENSIONS
    .iter()
    .any(|extension| has_extension(path, extension))
}

fn has_extension(path: &Path, extension: &str) -> bool {
  path
    .extension()
    .and_then(OsStr::to_str)
    .is_some_and(|candidate| candidate.eq_ignore_ascii_case(extension))
}

#[cfg(test)]
mod tests {
  use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
  };

  use super::{find_matching, stem_matches};

  fn temp_directory() -> PathBuf {
    let nanos = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map(|duration| duration.as_nanos())
      .unwrap_or(0);
    let directory =
      std::env::temp_dir().join(format!("bitwave-subtitles-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&directory).expect("create temporary subtitle directory");
    directory
  }

  fn touch(path: &Path) {
    fs::write(path, b"").expect("create test file");
  }

  #[test]
  fn stem_matches_exact_and_arbitrary_suffix() {
    assert!(stem_matches(OsStr::new("video"), OsStr::new("video")));
    assert!(stem_matches(OsStr::new("video"), OsStr::new("video.sc")));
    assert!(stem_matches(OsStr::new("video"), OsStr::new("video.JPSC")));
    assert!(stem_matches(
      OsStr::new("video"),
      OsStr::new("video.sc.zh-CN")
    ));
    assert!(stem_matches(
      OsStr::new("Movie.2024"),
      OsStr::new("Movie.2024.zh-CN")
    ));
  }

  #[test]
  fn stem_rejects_other_names_and_bare_prefixes() {
    assert!(!stem_matches(OsStr::new("video"), OsStr::new("video2")));
    assert!(!stem_matches(
      OsStr::new("video"),
      OsStr::new("video-extra")
    ));
    assert!(!stem_matches(OsStr::new("video"), OsStr::new("other")));
    assert!(!stem_matches(OsStr::new("video"), OsStr::new("")));
  }

  #[test]
  fn finds_only_subtitles_belonging_to_the_video() {
    let directory = temp_directory();
    let video = directory.join("video.mp4");
    touch(&video);
    touch(&directory.join("video.ass"));
    touch(&directory.join("video.sc.ass"));
    touch(&directory.join("video.JPSC.ass"));
    touch(&directory.join("video.srt"));
    touch(&directory.join("video.ASS"));
    touch(&directory.join("video2.ass"));
    touch(&directory.join("other.ass"));
    touch(&directory.join("video.txt"));

    let found = find_matching(&video);
    let names = found
      .iter()
      .filter_map(|path| path.file_name().and_then(|name| name.to_str()))
      .collect::<Vec<_>>();

    assert_eq!(
      names,
      vec![
        "video.ASS",
        "video.JPSC.ass",
        "video.ass",
        "video.sc.ass",
        "video.srt"
      ]
    );

    fs::remove_dir_all(directory).expect("remove temporary subtitle directory");
  }

  #[test]
  fn vobsub_pair_adds_only_the_index() {
    let directory = temp_directory();
    let video = directory.join("video.mkv");
    touch(&video);
    touch(&directory.join("video.idx"));
    touch(&directory.join("video.sub"));

    let found = find_matching(&video);
    let names = found
      .iter()
      .filter_map(|path| path.file_name().and_then(|name| name.to_str()))
      .collect::<Vec<_>>();

    assert_eq!(names, vec!["video.idx"]);
    fs::remove_dir_all(directory).expect("remove temporary subtitle directory");
  }
}
