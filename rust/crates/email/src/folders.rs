//! The folders the user made (Gmail: labels), shown as spaces: a folder's chats are the threads
//! with mail in it, and a folder in another one is a space in that space.
//!
//! Mail that's only in such a folder isn't in the inbox, so its chat is low priority and doesn't
//! notify. A folder without chats (in the range of time that's read) isn't shown.

use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use estuary_base::{
    api::types::{ChatSummary, Membership, RoomAccess, SpaceChild, SpaceChildren},
    error::CoreError,
    networks::{NetworkSpace, NetworkSpaceView},
    util::watch_stream,
};
use futures_util::{StreamExt, stream::BoxStream};
use rusqlite::Connection;
use tokio::sync::watch;

use crate::{imap::Role, view::Viewer};

/// The user's folders that have chats, or folders with chats.
pub(crate) fn list(conn: &Connection) -> rusqlite::Result<Vec<NetworkSpace>> {
    let mut folders: Vec<(Role, String, Vec<String>)> = conn
        .prepare_cached("SELECT role, name, path FROM folders WHERE path IS NOT NULL")?
        .query_map([], |row| {
            let path = serde_json::from_str(row.get_ref(2)?.as_str()?).unwrap_or_default();
            Ok((row.get(0)?, row.get(1)?, path))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut chats: HashMap<Role, Vec<String>> = HashMap::new();
    let mut stmt = conn.prepare_cached(
        "SELECT DISTINCT p.role, m.thread FROM placements p JOIN messages m ON m.id = p.message
         WHERE p.role GLOB 'own*' AND NOT m.is_hidden ORDER BY p.role, m.thread",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        chats.entry(row.get(0)?).or_default().push(row.get(1)?);
    }
    let with_chats: Vec<Vec<String>> = folders
        .iter()
        .filter(|(role, ..)| chats.contains_key(role))
        .map(|(.., path)| path.clone())
        .collect();
    folders.retain(|(.., path)| with_chats.iter().any(|with| with.starts_with(path)));
    // Folders come after those they're in.
    folders.sort_by(|(.., a), (.., b)| a.cmp(b));

    let mut spaces: Vec<NetworkSpace> = Vec::with_capacity(folders.len());
    for (i, (role, name, path)) in folders.iter().enumerate() {
        let parent = (0..i)
            .rev()
            .find(|j| folders[*j].2.len() < path.len() && path.starts_with(&folders[*j].2));
        let id = format!("folder:{name}");
        if let Some(parent) = parent {
            spaces[parent].children.push(id.clone());
        }
        let above = parent.map_or(0, |parent| folders[parent].2.len());
        spaces.push(NetworkSpace {
            id,
            name: path[above..].join("/"),
            avatar_url: None,
            member_count: 0,
            children: chats.remove(role).unwrap_or_default(),
            is_top_level: parent.is_none(),
        });
    }
    Ok(spaces)
}

/// An open folder.
pub(crate) struct FolderView {
    viewer: Viewer,
    id: String,
    folders: watch::Receiver<Option<Vec<NetworkSpace>>>,
    chats: watch::Receiver<Option<Vec<ChatSummary>>>,
}

impl FolderView {
    pub(crate) fn new(
        viewer: Viewer,
        id: &str,
        folders: watch::Receiver<Option<Vec<NetworkSpace>>>,
        chats: watch::Receiver<Option<Vec<ChatSummary>>>,
    ) -> Self {
        Self {
            viewer,
            id: id.to_owned(),
            folders,
            chats,
        }
    }
}

/// The chats in `folder` and in the folders in it.
fn chats_in<'a>(folder: &'a NetworkSpace, folders: &'a [NetworkSpace]) -> HashSet<&'a str> {
    let mut found = HashSet::new();
    for child in &folder.children {
        match folders.iter().find(|folder| folder.id == *child) {
            Some(inner) => found.extend(chats_in(inner, folders)),
            None => {
                found.insert(child.as_str());
            }
        }
    }
    found
}

/// What's in folder `id`; nothing if it's gone.
fn children(
    viewer: &Viewer,
    id: &str,
    folders: &[NetworkSpace],
    chats: &[ChatSummary],
) -> Vec<SpaceChild> {
    let Some(folder) = folders.iter().find(|folder| folder.id == id) else {
        return Vec::new();
    };
    let names: HashMap<&str, &str> = chats
        .iter()
        .map(|chat| (chat.chat.id.as_str(), chat.name.as_str()))
        .collect();
    folder
        .children
        .iter()
        .filter_map(|child| {
            let inner = folders.iter().find(|folder| folder.id == *child);
            let name = match inner {
                Some(inner) => &inner.name,
                None => *names.get(child.as_str())?,
            };
            Some(SpaceChild {
                chat: viewer.chat(child),
                name: name.to_owned(),
                topic: None,
                avatar_url: None,
                member_count: 0,
                suggested: false,
                is_space: inner.is_some(),
                children_count: inner.map_or(0, |inner| chats_in(inner, folders).len() as u64),
                membership: Membership::Joined,
                alias: None,
                access: RoomAccess::Open,
            })
        })
        .collect()
}

#[async_trait]
impl NetworkSpaceView for FolderView {
    fn subscribe(&self) -> BoxStream<'static, SpaceChildren> {
        let (viewer, id) = (self.viewer.clone(), self.id.clone());
        let chats = self.chats.clone();
        watch_stream(self.folders.clone())
            .filter_map(move |folders| {
                let children = folders.map(|folders| {
                    let chats = chats.borrow();
                    children(&viewer, &id, &folders, chats.as_deref().unwrap_or_default())
                });
                async move {
                    Some(SpaceChildren {
                        children: children?,
                        loading: false,
                        complete: true,
                    })
                }
            })
            .boxed()
    }

    async fn load_more(&self) -> Result<(), CoreError> {
        Ok(())
    }

    async fn join(&self, _chat_id: &str) -> Result<ChatSummary, CoreError> {
        Err(CoreError::unsupported("a folder's chats are all yours"))
    }
}
