//! What is stored per track comes from every tag a file carries.

use super::wav;
use djcraft_library::tags::read_tags;
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, ItemKey, Tag, TagType};

#[test]
fn fields_missing_from_the_primary_tag_come_from_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file name.wav");
    wav(&path, 2.0, 440.0);
    let mut tagged = lofty::read_from_path(&path).unwrap();
    // RIFF INFO is a WAV's primary tag: title and artist there, the rest only in ID3v2.
    let mut info = Tag::new(TagType::RiffInfo);
    info.set_title("Title".into());
    info.set_artist("Artist".into());
    tagged.insert_tag(info);
    let mut id3 = Tag::new(TagType::Id3v2);
    id3.set_album("Album".into());
    id3.set_genre("House".into());
    id3.set_year(2021);
    id3.set_comment("Comment".into());
    // MP3s carry the tempo in `TBPM`.
    id3.insert_text(ItemKey::IntegerBpm, "124".into());
    id3.insert_text(ItemKey::InitialKey, "Am".into());
    tagged.insert_tag(id3);
    tagged.save_to_path(&path, WriteOptions::default()).unwrap();

    let t = read_tags(&path);
    assert_eq!((t.title.as_str(), t.artist.as_str()), ("Title", "Artist"));
    assert_eq!((t.album.as_str(), t.genre.as_str(), t.comment.as_str()), ("Album", "House", "Comment"));
    assert_eq!(t.year, Some(2021));
    assert_eq!(t.bpm, Some(124.0));
    assert_eq!(t.key.as_deref(), Some("Am"));
    assert!((t.duration_secs - 2.0).abs() < 0.05, "duration before analysis");
    assert!(t.bitrate_kbps.is_some());
}
