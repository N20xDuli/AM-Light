//! Parts of the album, playlist and artist pages around the song list.
use super::*;

pub(in crate::app_ui) const DISC_HEADER_H: f32 = 40.0;

/// Whether an album column would say anything. The first rows are enough to tell.
pub(in crate::app_ui) fn lists_albums(tracks: &[AgentTrackInput]) -> bool {
    tracks.iter().take(40).any(|t| {
        let album = t.album_name.trim();
        !album.is_empty() && album != t.name.trim()
    })
}

/// `(row, disc number)` where each disc begins; empty for an album on a single disc.
pub(in crate::app_ui) fn disc_starts(tracks: &[AgentTrackInput]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (idx, tr) in tracks.iter().enumerate() {
        // Without a number on every song the headers would be guesswork.
        let Some(disc) = track_disc(tr) else {
            return Vec::new();
        };
        match out.last() {
            Some(&(_, last)) if last == disc => {}
            Some(&(_, last)) if last > disc => return Vec::new(),
            _ => out.push((idx, disc)),
        }
    }
    if out.len() < 2 {
        out.clear();
    }
    out
}

/// Album artist a row is compared with, so the name isn't repeated on every song.
pub(in crate::app_ui) fn album_artist_of(detail: &ContainerDetailData) -> &str {
    let named = album_subtitle_artist_segment(&detail.subtitle);
    if !named.is_empty() {
        return named;
    }
    // No artist in the header: leave it out of the rows only if all songs share it.
    match detail.tracks.split_first() {
        Some((first, rest)) if rest.iter().all(|t| t.artist_name == first.artist_name) => {
            &first.artist_name
        }
        _ => "",
    }
}

pub(in crate::app_ui) fn all_hires(tracks: &[AgentTrackInput]) -> bool {
    !tracks.is_empty()
        && tracks
            .iter()
            .all(|t| t.audio_traits.iter().any(|a| a == "hi-res-lossless"))
}

/// Adds what Apple Music says about a song on this page but no other list needs.
pub(in crate::app_ui) fn with_am_marks(
    mut tr: AgentTrackInput,
    item: &Value,
    in_album: bool,
) -> AgentTrackInput {
    let attr = |key: &str| item.pointer(&format!("/attributes/{key}"));
    let rating = attr("contentRating")
        .or_else(|| item.pointer("/relationships/catalog/data/0/attributes/contentRating"))
        .and_then(Value::as_str);
    if rating == Some("explicit") {
        tr.audio_traits.push(TRAIT_EXPLICIT.to_string());
    }
    if in_album {
        tr.audio_traits.extend(album_position_traits(
            attr("discNumber").and_then(Value::as_u64),
            attr("trackNumber").and_then(Value::as_u64),
        ));
    }
    tr
}
