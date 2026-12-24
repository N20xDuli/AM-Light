//! Playlists the user makes from local and NAS songs, and the songs taken off the local list.
//! Both live in `local_user_library.json`, apart from the rebuildable scan index.

use super::*;

const USER_PLAYLIST_ID_PREFIX: &str = "user-playlist-";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserPlaylistTrack {
    #[serde(flatten)]
    pub track: AgentTrackInput,
    /// Lets a song play that is not in any scanned folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserPlaylist {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub tracks: Vec<UserPlaylistTrack>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserLibrary {
    #[serde(default)]
    pub playlists: Vec<UserPlaylist>,
    /// Ids of songs left out of every scan result. The files themselves are not touched.
    #[serde(default)]
    pub excluded: HashSet<String>,
}

/// The library together with the file it was read from.
static USER_LIBRARY: RwLock<Option<(PathBuf, Arc<UserLibrary>)>> = RwLock::new(None);
static UNSAVED: AtomicBool = AtomicBool::new(false);
static SAVE_LOCK: Mutex<()> = Mutex::new(());
/// The file exists but could not be opened, so its playlists are not in memory.
static READ_FAILED: AtomicBool = AtomicBool::new(false);

pub fn is_user_playlist_id(id: &str) -> bool {
    id.starts_with(USER_PLAYLIST_ID_PREFIX)
}

fn read_from_disk(path: &Path) -> UserLibrary {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                crate::logger::warn("LocalMedia", &format!("could not open local playlists: {e}"));
                READ_FAILED.store(true, Ordering::Release);
            }
            return UserLibrary::default();
        }
    };
    serde_json::from_slice(&raw).unwrap_or_else(|e| {
        crate::logger::warn("LocalMedia", &format!("local playlists file is unreadable: {e}"));
        let _ = fs::write(path.with_extension("json.corrupt"), &raw);
        UserLibrary::default()
    })
}

/// Reads the file on the first call, later calls only touch memory.
pub fn user_library() -> Arc<UserLibrary> {
    let Some(path) = crate::paths::local_user_library_path() else {
        return Arc::default();
    };
    if let Ok(guard) = USER_LIBRARY.read() {
        if let Some((from, lib)) = guard.as_ref() {
            if *from == path {
                return Arc::clone(lib);
            }
        }
    }
    let Ok(mut guard) = USER_LIBRARY.write() else {
        return Arc::default();
    };
    match guard.as_ref() {
        Some((from, lib)) if *from == path => Arc::clone(lib),
        _ => {
            let lib = Arc::new(read_from_disk(&path));
            *guard = Some((path, Arc::clone(&lib)));
            lib
        }
    }
}

/// A file that another program held open is read again before it could be replaced.
fn read_again_if_failed(path: &Path, lib: &mut Arc<UserLibrary>) {
    if !READ_FAILED.swap(false, Ordering::AcqRel) {
        return;
    }
    let stored = read_from_disk(path);
    if READ_FAILED.load(Ordering::Acquire) {
        return;
    }
    let lib = Arc::make_mut(lib);
    let known: HashSet<String> = lib.playlists.iter().map(|p| p.id.clone()).collect();
    lib.playlists.extend(stored.playlists.into_iter().filter(|p| !known.contains(&p.id)));
    lib.excluded.extend(stored.excluded);
}

/// Changes the library in memory. Follow up with [`save_user_library_blocking`] off the UI thread.
pub fn update_user_library<R>(change: impl FnOnce(&mut UserLibrary) -> R) -> Option<R> {
    let _ = user_library();
    let mut guard = USER_LIBRARY.write().ok()?;
    let (path, lib) = guard.as_mut()?;
    read_again_if_failed(path, lib);
    let result = change(Arc::make_mut(lib));
    UNSAVED.store(true, Ordering::Release);
    Some(result)
}

/// Writes pending changes. Every save writes the newest state, so late saves cannot undo others.
pub fn save_user_library_blocking() {
    let Ok(_one_at_a_time) = SAVE_LOCK.lock() else {
        return;
    };
    if !UNSAVED.swap(false, Ordering::AcqRel) {
        return;
    }
    if let Ok(mut guard) = USER_LIBRARY.write() {
        if let Some((path, lib)) = guard.as_mut() {
            read_again_if_failed(path, lib);
        }
    }
    let Some((path, lib)) = USER_LIBRARY.read().ok().and_then(|g| g.clone()) else {
        return;
    };
    // Never replace playlists that were not loaded: move their file aside first.
    let kept = if READ_FAILED.load(Ordering::Acquire) {
        fs::rename(&path, path.with_extension("json.unread"))
            .map(|()| READ_FAILED.store(false, Ordering::Release))
    } else {
        Ok(())
    };
    let written = kept
        .map_err(|e| e.to_string())
        .and_then(|()| serde_json::to_vec(lib.as_ref()).map_err(|e| e.to_string()))
        .and_then(|json| crate::plugins::secret_store::atomic_write_bytes(&path, &json));
    if let Err(e) = written {
        UNSAVED.store(true, Ordering::Release);
        crate::logger::warn("LocalMedia", &format!("could not save local playlists: {e}"));
    }
}

impl UserLibrary {
    /// Returns the new playlist's id.
    pub fn create_playlist(&mut self, name: &str, tracks: &[AgentTrackInput]) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let salt = SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let hash = md5_hex(format!("{nanos}-{salt}-{name}").as_bytes());
        let id = format!("{USER_PLAYLIST_ID_PREFIX}{}", &hash[..16]);
        self.playlists.insert(
            0,
            UserPlaylist { id: id.clone(), name: name.trim().to_string(), tracks: Vec::new() },
        );
        self.add_tracks(&id, tracks);
        id
    }

    pub fn rename_playlist(&mut self, id: &str, name: &str) {
        if let Some(pl) = self.playlists.iter_mut().find(|p| p.id == id) {
            pl.name = name.trim().to_string();
        }
    }

    /// Adds the songs that are not in the playlist yet and returns their number.
    pub fn add_tracks(&mut self, id: &str, tracks: &[AgentTrackInput]) -> usize {
        let Some(pl) = self.playlists.iter_mut().find(|p| p.id == id) else {
            return 0;
        };
        let mut present: HashSet<String> = pl.tracks.iter().map(|t| t.track.id.clone()).collect();
        let before = pl.tracks.len();
        for track in tracks.iter().filter(|t| !t.id.is_empty()) {
            if present.insert(track.id.clone()) {
                pl.tracks.push(UserPlaylistTrack {
                    track: without_account_cover(track),
                    path: find_local_track_path(&track.id)
                        .filter(|p| p.to_str().is_some() && !is_cue_track_id(&track.id)),
                });
            }
        }
        pl.tracks.len() - before
    }

    pub fn remove_track(&mut self, id: &str, track_id: &str) {
        if let Some(pl) = self.playlists.iter_mut().find(|p| p.id == id) {
            pl.tracks.retain(|t| t.track.id != track_id);
        }
    }
}

/// The playlist's songs with the tags and covers of the last scan.
fn current_tracks(pl: &UserPlaylist) -> Vec<AgentTrackInput> {
    let records = TRACK_RECORDS_BY_ID.read().ok();
    pl.tracks
        .iter()
        .map(|t| {
            records
                .as_ref()
                .and_then(|r| r.get(&t.track.id))
                .map_or_else(|| t.track.clone(), |r| r.track.clone())
        })
        .collect()
}

fn playlist_card(pl: &UserPlaylist, tracks: &[AgentTrackInput]) -> LocalCard {
    LocalCard {
        id: pl.id.clone(),
        kind: "local-playlist".to_string(),
        title: pl.name.clone(),
        subtitle: format!("{} 首曲目", tracks.len()),
        artwork_url: tracks.iter().find_map(|t| t.artwork_url.clone()),
        badge: Some("播放列表".to_string()),
        track_input: tracks.first().cloned(),
        ..Default::default()
    }
}

pub fn user_playlist_cards() -> Vec<LocalCard> {
    user_library()
        .playlists
        .iter()
        .map(|pl| playlist_card(pl, &current_tracks(pl)))
        .collect()
}

/// Memory only, so the UI thread may call it.
pub fn user_playlist_detail(id: &str) -> Option<LocalDetail> {
    let library = user_library();
    let pl = library.playlists.iter().find(|p| p.id == id)?;
    for t in &pl.tracks {
        if let Some(path) = &t.path {
            keep_local_path(&t.track.id, path);
        }
    }
    let tracks = current_tracks(pl);
    let card = playlist_card(pl, &tracks);
    Some(LocalDetail {
        id: card.id,
        kind: card.kind,
        title: card.title,
        subtitle: card.subtitle,
        description: card.description,
        artwork_url: card.artwork_url,
        tracks,
        related_albums: Vec::new(),
    })
}
