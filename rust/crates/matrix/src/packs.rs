//! Managing image packs (custom emoji and stickers, MSC2545 as clients use it today): the
//! user's own (account data `im.ponies.user_emotes`), a room's (state `im.ponies.room_emotes`,
//! key ""), and which rooms' packs the user uses in every chat (`im.ponies.emote_rooms`). Fields
//! other clients put in them are kept as they are.

use std::time::Duration;

use futures_util::future::join_all;
use matrix_sdk::{
    Client, HttpError, Room,
    config::RequestConfig,
    ruma::{
        RoomId,
        api::{
            client::{config::get_global_account_data, state::get_state_event_for_key},
            error::ErrorKind,
        },
        events::{GlobalAccountDataEventType, StateEventType},
    },
};
use serde_json::{Map, Value};

use estuary_base::{
    api::types::{EditablePack, ImagePack},
    error::CoreError,
};

pub(super) const USER_PACK: &str = "im.ponies.user_emotes";
const ROOM_PACK: &str = "im.ponies.room_emotes";
const PACK_ROOMS: &str = "im.ponies.emote_rooms";

/// Whose pack.
#[derive(Clone, Copy)]
pub(super) enum Target<'a> {
    Own,
    Room(&'a Room),
}

fn failed(action: &'static str) -> impl FnOnce(matrix_sdk::Error) -> CoreError {
    move |e| CoreError::network(format!("{action}: {e}"))
}

/// For what a screen waits for: the SDK's own requests are tried again for 15 minutes.
pub(super) fn soon() -> RequestConfig {
    RequestConfig::new().timeout(Duration::from_secs(15)).retry_limit(2)
}

/// `found`, or `None` if the server says there's nothing. Any other failure stays one: a pack that
/// can't be loaded isn't an empty one, saving that would lose its pictures.
fn or_none<T>(found: Result<T, HttpError>) -> Result<Option<T>, HttpError> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(e) if matches!(e.client_api_error_kind(), Some(ErrorKind::NotFound)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The user's account data `kind`, from the server.
pub(super) async fn fetch_account_data(client: &Client, kind: &str) -> Result<Option<String>, matrix_sdk::Error> {
    let own = client.user_id().ok_or(matrix_sdk::Error::AuthenticationRequired)?;
    let request = get_global_account_data::v3::Request::new(own.to_owned(), GlobalAccountDataEventType::from(kind));
    let found = or_none(client.send(request).with_request_config(soon()).await)?;
    Ok(found.map(|response| response.account_data.json().get().to_owned()))
}

/// The user's account data `kind`, as last synced.
async fn stored_account_data(client: &Client, kind: &str) -> Result<Map<String, Value>, CoreError> {
    let raw = client
        .account()
        .account_data_raw(GlobalAccountDataEventType::from(kind))
        .await
        .map_err(failed("cannot read your packs"))?;
    Ok(raw.and_then(|raw| serde_json::from_str(raw.json().get()).ok()).unwrap_or_default())
}

/// The pack on the server (an empty one if there's none yet).
async fn load(client: &Client, target: Target<'_>) -> Result<Map<String, Value>, CoreError> {
    let json = match target {
        Target::Own => fetch_account_data(client, USER_PACK)
            .await
            .map_err(failed("cannot load your pack"))?,
        Target::Room(room) => {
            let request = get_state_event_for_key::v3::Request::new(
                room.room_id().to_owned(),
                StateEventType::from(ROOM_PACK),
                String::new(),
            );
            or_none(client.send(request).with_request_config(soon()).await)
                .map_err(|e| CoreError::network(format!("cannot load the room's pack: {e}")))?
                .map(|r| r.event_or_content.get().to_owned())
        }
    };
    Ok(json
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

async fn save(client: &Client, target: Target<'_>, pack: Map<String, Value>) -> Result<(), CoreError> {
    match target {
        Target::Own => {
            let raw = serde_json::value::to_raw_value(&pack)
                .map_err(|e| CoreError::storage(format!("cannot save your pack: {e}")))?;
            client
                .account()
                .set_account_data_raw(
                    GlobalAccountDataEventType::from(USER_PACK),
                    matrix_sdk::ruma::serde::Raw::from_json(raw),
                )
                .await
                .map_err(failed("cannot save your pack"))?;
        }
        Target::Room(room) => {
            room.send_state_event_raw(ROOM_PACK, "", Value::Object(pack))
                .await
                .map_err(failed("cannot save the room's pack"))?;
        }
    }
    super::extras::forget_packs();
    Ok(())
}

/// The pack's pictures, by shortcode (made if missing).
fn images(pack: &mut Map<String, Value>) -> Result<&mut Map<String, Value>, CoreError> {
    match pack
        .entry("images")
        .or_insert_with(|| Value::Object(Map::new()))
    {
        Value::Object(images) => Ok(images),
        _ => Err(CoreError::storage("the pack can't be read")),
    }
}

/// `name` as a shortcode (letters, digits, "-" and "_"), unique among `images` (but for `own`,
/// the picture's current one).
fn shortcode(images: &Map<String, Value>, name: &str, own: Option<&str>) -> String {
    let base: String = name
        .trim()
        .trim_matches(':')
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' })
        .collect::<String>()
        .trim_matches('_')
        .chars()
        .take(32)
        .collect();
    let base = if base.is_empty() { "image".to_owned() } else { base };
    let taken = |code: &str| images.contains_key(code) && Some(code) != own;
    let mut code = base.clone();
    let mut n = 2;
    while taken(&code) {
        code = format!("{base}_{n}");
        n += 1;
    }
    code
}

fn usage(emoji: bool, sticker: bool) -> Value {
    let mut usage = Vec::new();
    if emoji {
        usage.push("emoticon");
    }
    if sticker {
        usage.push("sticker");
    }
    serde_json::json!(usage)
}

/// Adds the `mxc://` picture `url` as `name` (made a unique shortcode), used as an emoji and/or
/// a sticker. Returns its shortcode.
pub(super) async fn add(
    client: &Client,
    target: Target<'_>,
    url: &str,
    name: &str,
    info: Option<Value>,
    emoji: bool,
    sticker: bool,
) -> Result<String, CoreError> {
    if !url.starts_with("mxc://") {
        return Err(CoreError::invalid_argument("not a Matrix image"));
    }
    let mut pack = load(client, target).await?;
    let images = images(&mut pack)?;
    let code = shortcode(images, name, None);
    let mut image = Map::new();
    image.insert("url".into(), url.into());
    image.insert("body".into(), name.trim().into());
    image.insert("usage".into(), usage(emoji, sticker));
    if let Some(info) = info {
        image.insert("info".into(), info);
    }
    images.insert(code.clone(), Value::Object(image));
    save(client, target, pack).await?;
    Ok(code)
}

/// Renames picture `code` to `name` and sets what it's used as.
pub(super) async fn edit(
    client: &Client,
    target: Target<'_>,
    code: &str,
    name: &str,
    emoji: bool,
    sticker: bool,
) -> Result<(), CoreError> {
    if !emoji && !sticker {
        return Err(CoreError::invalid_argument("use it as an emoji, a sticker or both"));
    }
    let mut pack = load(client, target).await?;
    let images = images(&mut pack)?;
    let new_code = shortcode(images, name, Some(code));
    let mut image = images
        .remove(code)
        .ok_or_else(|| CoreError::not_found("that picture"))?;
    if let Value::Object(fields) = &mut image {
        fields.insert("usage".into(), usage(emoji, sticker));
    }
    images.insert(new_code, image);
    save(client, target, pack).await
}

/// Takes picture `code` out of the pack.
pub(super) async fn remove(client: &Client, target: Target<'_>, code: &str) -> Result<(), CoreError> {
    let mut pack = load(client, target).await?;
    if images(&mut pack)?.remove(code).is_none() {
        return Ok(());
    }
    save(client, target, pack).await
}

/// Names the pack.
pub(super) async fn rename(client: &Client, target: Target<'_>, name: &str) -> Result<(), CoreError> {
    let mut pack = load(client, target).await?;
    let meta = pack
        .entry("pack")
        .or_insert_with(|| Value::Object(Map::new()));
    if let Value::Object(meta) = meta {
        meta.insert("display_name".into(), name.trim().into());
    }
    save(client, target, pack).await
}

/// The rooms whose packs (key "") the user uses in every chat.
async fn rooms_used(client: &Client) -> Result<Map<String, Value>, CoreError> {
    Ok(fetch_account_data(client, PACK_ROOMS)
        .await
        .map_err(failed("cannot load your packs"))?
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

fn uses(rooms_used: &Map<String, Value>, room: &RoomId) -> bool {
    rooms_used
        .get("rooms")
        .and_then(|rooms| rooms.get(room.as_str()))
        .and_then(|keys| keys.get(""))
        .is_some()
}

/// Uses (or stops using) `room`'s pack in every chat.
pub(super) async fn use_everywhere(client: &Client, room: &RoomId, on: bool) -> Result<(), CoreError> {
    let mut data = rooms_used(client).await?;
    let rooms = data
        .entry("rooms")
        .or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(rooms) = rooms else {
        return Err(CoreError::storage("your packs can't be read"));
    };
    if on {
        let keys = rooms
            .entry(room.as_str())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(keys) = keys {
            keys.insert(String::new(), Value::Object(Map::new()));
        }
    } else if let Some(Value::Object(keys)) = rooms.get_mut(room.as_str()) {
        keys.remove("");
        if keys.is_empty() {
            rooms.remove(room.as_str());
        }
    }
    let raw = serde_json::value::to_raw_value(&data)
        .map_err(|e| CoreError::storage(format!("cannot save your packs: {e}")))?;
    client
        .account()
        .set_account_data_raw(
            GlobalAccountDataEventType::from(PACK_ROOMS),
            matrix_sdk::ruma::serde::Raw::from_json(raw),
        )
        .await
        .map_err(failed("cannot save your packs"))?;
    super::extras::forget_packs();
    Ok(())
}

fn to_pack(id: String, fallback_name: String, pack: Map<String, Value>) -> ImagePack {
    let raw = serde_json::from_value(Value::Object(pack)).unwrap_or_default();
    super::extras::to_pack(id, fallback_name, raw)
}

fn own(pack: Map<String, Value>) -> EditablePack {
    EditablePack {
        pack: to_pack("user:im.ponies.user_emotes".to_owned(), "Your pack".to_owned(), pack),
        can_edit: true,
        used_everywhere: false,
    }
}

/// The user's own pack as last synced, to show while [`editable`] asks the server.
pub(super) async fn own_stored(client: &Client) -> Result<EditablePack, CoreError> {
    stored_account_data(client, USER_PACK).await.map(own)
}

/// The pack of `target`, with what the user may do with it.
pub(super) async fn editable(client: &Client, target: Target<'_>) -> Result<EditablePack, CoreError> {
    let pack = load(client, target).await?;
    match target {
        Target::Own => Ok(own(pack)),
        Target::Room(room) => {
            let own = client.user_id().map(ToOwned::to_owned);
            let can_edit = match (own, room.power_levels().await) {
                (Some(own), Ok(levels)) => levels.user_can_send_state(&own, StateEventType::from(ROOM_PACK)),
                _ => false,
            };
            let name = room
                .cached_display_name()
                .map_or_else(|| "This room".to_owned(), |n| n.to_string());
            Ok(EditablePack {
                pack: to_pack(format!("{}:{ROOM_PACK}", room.room_id()), name, pack),
                can_edit,
                used_everywhere: uses(&rooms_used(client).await?, room.room_id()),
            })
        }
    }
}

/// The rooms of `data` (see [`rooms_used`]) that the user is in.
fn rooms_in(client: &Client, data: &Map<String, Value>) -> Vec<Room> {
    let rooms = data.get("rooms").and_then(Value::as_object);
    rooms
        .into_iter()
        .flatten()
        .filter(|(_, keys)| keys.get("").is_some())
        .filter_map(|(room, _)| client.get_room(&RoomId::parse(room).ok()?))
        .take(30)
        .collect()
}

fn room_pack(room: &Room, pack: Map<String, Value>) -> ImagePack {
    let name = room.cached_display_name().map_or_else(|| "This room".to_owned(), |n| n.to_string());
    to_pack(room.room_id().to_string(), name, pack)
}

/// The packs of rooms the user uses in every chat, with their room's id as the pack id.
pub(super) async fn used_everywhere(client: &Client) -> Result<Vec<ImagePack>, CoreError> {
    let rooms = rooms_in(client, &rooms_used(client).await?);
    // One that can't be loaded still shows, without its picture.
    let load = |room: Room| async move {
        room_pack(&room, load(client, Target::Room(&room)).await.unwrap_or_default())
    };
    Ok(join_all(rooms.into_iter().map(load)).await)
}

/// As [`used_everywhere`], but as last synced and so without pictures.
pub(super) async fn used_everywhere_stored(client: &Client) -> Result<Vec<ImagePack>, CoreError> {
    let data = stored_account_data(client, PACK_ROOMS).await?;
    Ok(rooms_in(client, &data).iter().map(|room| room_pack(room, Map::new())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcodes_are_clean_and_unique() {
        let mut images = Map::new();
        images.insert("party".into(), Value::Null);
        assert_eq!(shortcode(&images, ":party:", None), "party_2");
        assert_eq!(shortcode(&images, "party", Some("party")), "party");
        assert_eq!(shortcode(&images, "big wave!", None), "big_wave");
        assert_eq!(shortcode(&images, "  ", None), "image");
        assert_eq!(usage(true, false), serde_json::json!(["emoticon"]));
    }
}
