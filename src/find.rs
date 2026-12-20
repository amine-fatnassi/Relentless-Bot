//! What someone typed after /play, turned into songs.
use crate::models::Song;
use crate::ytm::YtMusic;

#[derive(Debug, PartialEq)]
pub enum Ask {
    Song(String),
    Playlist(String),
    Search(String),
}

/// A link to a song inside a playlist means that song; a link to the playlist itself means all of it.
pub fn read(text: &str) -> Result<Ask, String> {
    let text = text.trim();
    if !text.starts_with("http://") && !text.starts_with("https://") {
        return if text.is_empty() { Err("Type a song name or a YouTube link.".into()) } else { Ok(Ask::Search(text.into())) };
    }
    let bad = || "I can only play YouTube and YouTube Music links.".to_string();
    let url = reqwest::Url::parse(text).map_err(|_| bad())?;
    let host = url.host_str().unwrap_or_default();
    let path: Vec<&str> = url.path_segments().map(|p| p.collect()).unwrap_or_default();
    let param = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
    let video = if host == "youtu.be" {
        path.first().map(|s| s.to_string())
    } else if host == "youtube.com" || host.ends_with(".youtube.com") {
        match path.as_slice() {
            ["shorts" | "live" | "embed", id, ..] => Some(id.to_string()),
            _ => param("v"),
        }
    } else {
        return Err(bad());
    };
    let safe = |id: &String| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if let Some(id) = video.filter(|id| id.len() == 11 && safe(id)) {
        return Ok(Ask::Song(id));
    }
    param("list").filter(safe).map(Ask::Playlist).ok_or_else(bad)
}

/// The songs, and the playlist's name when it was one.
pub async fn songs(ytm: &YtMusic, ask: Ask) -> Result<(Vec<Song>, Option<String>), String> {
    match ask {
        Ask::Song(id) => {
            let next = ytm.next(Some(&id), None, None, None).await.map_err(|e| e.message)?;
            // Not every video is listed by YouTube Music, but it may still play.
            let song = next.songs.into_iter().find(|s| s.id == id).unwrap_or(Song { title: "YouTube video".into(), id, ..Song::default() });
            Ok((vec![song], None))
        }
        Ask::Playlist(id) => {
            let page = ytm.playlist(&id, 5).await.map_err(|e| e.message)?;
            if page.songs.is_empty() {
                return Err("That playlist is empty or private.".into());
            }
            Ok((page.songs, Some(page.title)))
        }
        Ask::Search(text) => {
            for filter in ["", "songs"] {
                let page = ytm.search(&text, filter).await.map_err(|e| e.message)?;
                if let Some(song) = page.items.into_iter().find_map(|i| i.song) {
                    return Ok((vec![song], None));
                }
            }
            Err("I found nothing for that.".into())
        }
    }
}

/// Songs to offer while someone is still typing: the best matches first, then more songs.
pub async fn suggest(ytm: &YtMusic, text: &str) -> Vec<Song> {
    let Ok(Ask::Search(text)) = read(text) else { return vec![] };
    let (best, songs) = tokio::join!(ytm.search(&text, ""), ytm.search(&text, "songs"));
    let mut seen = std::collections::HashSet::new();
    [best, songs]
        .into_iter()
        .flatten()
        .flat_map(|page| page.items)
        .filter_map(|item| item.song)
        .filter(|song| seen.insert(song.id.clone()))
        .take(10)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_links() {
        let song = || Ok(Ask::Song("dQw4w9WgXcQ".into()));
        for link in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMVM1",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=x",
            "https://youtu.be/dQw4w9WgXcQ?t=3",
            "https://youtube.com/shorts/dQw4w9WgXcQ",
        ] {
            assert_eq!(read(link), song(), "{link}");
        }
        assert_eq!(read("https://music.youtube.com/playlist?list=PL_a-1"), Ok(Ask::Playlist("PL_a-1".into())));
        assert_eq!(read(" never gonna "), Ok(Ask::Search("never gonna".into())));
        for link in ["https://evil.com/watch?v=dQw4w9WgXcQ", "https://notyoutube.com/watch?v=dQw4w9WgXcQ", "https://youtube.com/", "https://youtu.be/../../x", ""] {
            assert!(read(link).is_err(), "{link}");
        }
    }
}
