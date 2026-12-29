//! A whole account against as much of Microsoft's API as is used (`testing/graph.rs`).

use serde_json::json;

use super::*;
use crate::{
    microsoft::MicrosoftSignIn,
    testing::graph::{Server, State, Trouble},
};

const RETURN: &str = "http://localhost:51234";

/// Signs in the way the app does; the browser is quick about it.
fn sign_in(server: &Server) -> (MicrosoftSignIn, String) {
    let sign_in = MicrosoftSignIn::start(server.settings(), Some(ME), RETURN).unwrap();
    let url = reqwest::Url::parse(sign_in.url()).unwrap();
    let state = url
        .query_pairs()
        .find(|(name, _)| name == "state")
        .unwrap()
        .1;
    let callback = format!("{RETURN}/?code=the-code&state={state}");
    (sign_in, callback)
}

async fn device(server: &Server) -> Device {
    let dir = new_dir();
    let registry = registry(&dir);
    let (sign_in, callback) = sign_in(server);
    let account = context()
        .finish_microsoft(&registry, &sign_in, &callback, None)
        .await
        .unwrap();
    assert_eq!(account.user_id, ME);
    assert_eq!(account.display_name.as_deref(), Some("Asha Rao"));
    let network = registry.get(&account.id).unwrap();
    Device {
        dir,
        registry,
        network,
    }
}

async fn on(server: &Server, what: &str, check: impl Fn(&mut State) -> bool) {
    eventually(what, async || check(&mut server.state())).await;
}

/// Once all folders have been read.
async fn synced(device: &Device) {
    let store = device.email().mailbox.store.clone();
    eventually("folders are read", async || {
        store
            .read(|conn| {
                conn.query_row(
                    "SELECT count(*) FROM folders WHERE role <> 'trash' AND since_ms IS NULL",
                    [],
                    |row| row.get::<_, i64>(0),
                )
            })
            .await
            .unwrap()
            == 0
    })
    .await;
}

/// The time to look for new mail has come.
fn look(device: &Device) {
    device.email().mailbox.wake.inbox.notify_one();
}

/// The time to read all folders has come.
fn look_everywhere(device: &Device) {
    device.email().mailbox.wake.all.notify_one();
}

#[tokio::test]
async fn reads_a_mailbox_and_goes_on_after_a_restart() {
    let server = Server::start().await;
    server.state().page = 2;
    for n in 0..5 {
        let subject = format!("Mail {n}");
        server.deliver("inbox", &from_ravi(&n.to_string(), &subject, &[], "Hello"));
    }
    server.deliver(
        "sentitems",
        &mail("s", ME, "ravi@example.net", "Sent one", &[], "From me"),
    );
    server.deliver("junkemail", &from_ravi("j", "Junk", &[], "No"));
    server.deliver_old("archive", &from_ravi("a", "Old", &[], "Too old"), 200);
    server.add_folder("work=", "Work", None);
    server.add_folder("p/1+", "Project", Some("work="));
    server.add_folder("in", "Tickets", Some("inbox"));
    server.deliver("p/1+", &from_ravi("w", "Plan", &[], "Ours"));
    server.deliver("in", &from_ravi("t", "Broken", &[], "Help"));
    server.state().busy = 2;

    let mut device = device(&server).await;
    let chats = device.chats("all mail", |chats| chats.len() == 8).await;
    assert!(chats.iter().any(|chat| chat.name == "Sent one"));
    assert!(
        chats
            .iter()
            .all(|chat| chat.name != "Junk" && chat.name != "Old")
    );
    synced(&device).await;
    let spaces = device.spaces("folders", |spaces| spaces.len() >= 3).await;
    let names: Vec<&str> = spaces.iter().map(|space| space.name.as_str()).collect();
    for name in ["Work", "Project", "Tickets"] {
        assert!(names.contains(&name), "{names:?}");
    }

    // Nothing is fetched again, and the sign-in still holds.
    server.state().requests.clear();
    device.restart().await;
    device
        .is("connected", |c| *c == ConnectionState::Connected)
        .await;
    server.deliver("inbox", &from_ravi("9", "Mail 9", &[], "New"));
    look(&device);
    device.chat("Mail 9").await;
    let fetched = server
        .state()
        .requests
        .iter()
        .filter(|request| request.ends_with("/$value"))
        .count();
    assert_eq!(fetched, 1);
}

#[tokio::test]
async fn new_mail_doesnt_wait_for_the_first_reading() {
    let server = Server::start().await;
    server.state().page = 20;
    for n in 0..60 {
        let id = n.to_string();
        server.deliver_old(
            "inbox",
            &from_ravi(&id, &format!("Mail {n}"), &[], "Hello"),
            1,
        );
    }
    server.state().mails_left = Some(20);
    let device = device(&server).await;
    let mut incoming = device.network.incoming();
    device.chats("the newest", |chats| chats.len() >= 12).await;
    server.deliver("inbox", &from_ravi("new", "Lunch", &[], "Hungry?"));
    look(&device);
    server.state().mails_left = Some(20);
    let told = timeout(WAIT, incoming.next()).await.unwrap().unwrap();
    assert_eq!(told.event_id, "new");
    let now = device
        .chats("lunch", |c| c.iter().any(|c| c.name == "Lunch"))
        .await;
    assert!(now.iter().all(|chat| chat.name != "Mail 0"));
    server.state().mails_left = None;
    device.chats("all", |chats| chats.len() == 61).await;
    synced(&device).await;
    // The folder's own list has it too: that's no second mail.
    look(&device);
    server.deliver("inbox", &from_ravi("next", "Tea", &[], "Later?"));
    look(&device);
    let told = timeout(WAIT, incoming.next()).await.unwrap().unwrap();
    assert_eq!(told.event_id, "next");
}

#[tokio::test]
async fn changes_go_both_ways() {
    let server = Server::start().await;
    server.deliver("inbox", &from_ravi("1", "Lunch", &[], "Hungry?"));
    server.deliver("inbox", &from_ravi("2", "Dinner", &[], "Later?"));
    server.deliver("inbox", &from_ravi("3", "Tea", &[], "Now?"));
    let device = device(&server).await;
    synced(&device).await;
    let lunch = device.chat("Lunch").await.chat.id;
    let tea = device.chat("Tea").await.chat.id;
    let mut incoming = device.network.incoming();

    device.network.mark_chat_read(&lunch).await.unwrap();
    device.network.star(&lunch, "1", true).await.unwrap();
    on(&server, "read and starred", |state| {
        let mail = state.by_id("1").unwrap();
        mail.read && mail.flagged
    })
    .await;
    assert!(!server.state().by_id("2").unwrap().read);

    // Elsewhere: only what changed is said.
    server.change("2", &json!({ "isRead": true }));
    look(&device);
    device
        .chats("dinner is read", |chats| {
            chats
                .iter()
                .any(|c| c.name == "Dinner" && c.unread_count == 0)
        })
        .await;

    // Archived here, and back; never told as new.
    device.network.set_low_priority(&lunch, true).await.unwrap();
    on(&server, "archived", |state| state.ids("archive") == ["1"]).await;
    look_everywhere(&device);
    device
        .chats("still archived", |chats| {
            chats.iter().any(|c| c.name == "Lunch" && c.is_low_priority)
        })
        .await;
    device
        .network
        .set_low_priority(&lunch, false)
        .await
        .unwrap();
    on(&server, "back", |state| state.ids("inbox").len() == 3).await;

    // Archived and deleted elsewhere.
    server.move_mail("2", "archive");
    server.delete("3");
    look_everywhere(&device);
    device
        .chats("two left, one archived", |chats| {
            chats.len() == 2
                && chats
                    .iter()
                    .any(|c| c.name == "Dinner" && c.is_low_priority)
                && chats
                    .iter()
                    .any(|c| c.name == "Lunch" && !c.is_low_priority)
        })
        .await;
    assert!(device.network.mark_chat_read(&tea).await.is_err());

    // Deleted here.
    device.network.clear_chat(&lunch, true).await.unwrap();
    on(&server, "in the bin", |state| {
        state.ids("deleteditems") == ["1"]
    })
    .await;
    look_everywhere(&device);
    device.chats("one left", |chats| chats.len() == 1).await;
    assert!(
        timeout(Duration::from_millis(200), incoming.next())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_mailbox_without_an_archive_gets_one() {
    let server = Server::start().await;
    server.remove_folder("archive");
    server.deliver("inbox", &from_ravi("1", "Lunch", &[], "Hungry?"));
    let device = device(&server).await;
    synced(&device).await;
    let lunch = device.chat("Lunch").await.chat.id;
    device.network.set_low_priority(&lunch, true).await.unwrap();
    on(&server, "archived", |state| {
        state.ids("made-Archive") == ["1"]
    })
    .await;
    // It isn't one of the user's own folders.
    look_everywhere(&device);
    synced(&device).await;
    let spaces = device.spaces("no folders", |_| true).await;
    assert!(spaces.is_empty(), "{spaces:?}");
}

#[tokio::test]
async fn a_forgotten_cursor_loses_nothing() {
    let server = Server::start().await;
    for n in 0..5 {
        let subject = format!("Mail {n}");
        server.deliver("inbox", &from_ravi(&n.to_string(), &subject, &[], "Hello"));
    }
    let device = device(&server).await;
    synced(&device).await;
    device.chats("all", |chats| chats.len() == 5).await;
    let mut incoming = device.network.incoming();
    server.state().requests.clear();
    server.delete("2");
    server.change("3", &json!({ "isRead": true }));
    server.deliver("inbox", &from_ravi("new", "Lunch", &[], "Hungry?"));
    let version = u64::MAX;
    server.state().forgotten = version;
    look(&device);
    // The first list after that has to be a new one, which is good again.
    on(&server, "asked again", |state| {
        state
            .requests
            .iter()
            .filter(|r| r.contains("delta"))
            .count()
            >= 1
    })
    .await;
    server.state().forgotten = 0;
    look_everywhere(&device);
    let chats = device
        .chats("one gone, one new", |chats| {
            chats.len() == 5
                && chats.iter().all(|c| c.name != "Mail 2")
                && chats.iter().any(|c| c.name == "Lunch")
        })
        .await;
    assert!(
        chats
            .iter()
            .any(|c| c.name == "Mail 3" && c.unread_count == 0)
    );
    let told = timeout(WAIT, incoming.next()).await.unwrap().unwrap();
    assert_eq!(told.event_id, "new");
    assert!(
        timeout(Duration::from_millis(200), incoming.next())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn files_load_when_opened() {
    // One mail that is read whole, and one that is too big for that.
    for (size, is_small) in [(400, true), (400_000, false)] {
        let server = Server::start().await;
        server.deliver("inbox", &with_files("1", size));
        let device = device(&server).await;
        let mut chat = Chat::open(&device, "Report").await;
        let events = chat.texts(&["Here it is", "[report.pdf]"]).await;
        let listed = server
            .state()
            .requests
            .iter()
            .any(|request| request.ends_with("/attachments"));
        assert_eq!(listed, !is_small);
        let EventContent::Message {
            body: MessageBody::Media {
                media: Some(media), ..
            },
        } = &events[1].content
        else {
            panic!("{events:?}")
        };
        let data = device.network.load_media(&media.source).await.unwrap();
        assert_eq!(data, "ABC".repeat(size / 4).as_bytes());
        let page = device.email().original("1", false, None).await.unwrap();
        assert!(page.has_remote_pictures);
        assert!(page.html.contains("data:image/png;base64,iVBORw0KGgo="));
        let source = chat.timeline.event_source("1").await.unwrap();
        assert!(source.starts_with("Message-ID: <1>"));
        server.hang_up();
        device.network.load_media(&media.source).await.unwrap();
    }
}

#[tokio::test]
async fn mails_go_out() {
    let server = Server::start().await;
    server.deliver("inbox", &from_ravi("1", "Lunch", &[], "Hungry?"));
    let device = device(&server).await;
    synced(&device).await;
    let mut chat = Chat::open(&device, "Lunch").await;
    let sent = |count: usize| {
        move |events: &[TimelineEvent]| {
            events.len() == count && events[count - 1].send_state == SendState::Sent
        }
    };

    device.send(&chat.id, "Yes!", Vec::new()).await;
    chat.until("sent", sent(2)).await;
    on(&server, "in Sent", |state| {
        state.ids("sentitems").len() == 1
    })
    .await;
    assert_eq!(server.state().mails.len(), 2, "no draft stays behind");

    // To someone the others don't know of, which the mail doesn't say.
    let text = written("Secret");
    let mut shown = device
        .email()
        .preview(&chat.id, text.clone(), None)
        .await
        .unwrap();
    shown.recipients.bcc.push(person("mia@example.org"));
    device.confirm(&chat.id, text, Vec::new(), &shown).await;
    chat.until("sent to her too", sent(3)).await;
    {
        let state = server.state();
        let mail = state.mails.last().unwrap();
        assert_eq!(
            (mail.folder.as_str(), &mail.bcc[..]),
            ("sentitems", &["mia@example.org".to_owned()][..])
        );
        assert!(!String::from_utf8_lossy(&mail.raw).contains("mia@"));
    }

    // A file that is too big for one request, and one that isn't.
    let big: Vec<u8> = (0..5_000_000u32).map(|n| (n % 251) as u8).collect();
    let files = vec![
        upload(&device.dir, "big.bin", "application/octet-stream", &big),
        upload(&device.dir, "small.pdf", "application/pdf", b"%PDF-small"),
    ];
    device.send(&chat.id, "Both files", files).await;
    chat.until("sent with files", |events| {
        events.len() == 6
            && events
                .iter()
                .all(|event| event.send_state == SendState::Sent)
    })
    .await;
    {
        let state = server.state();
        let mail = state.mails.last().unwrap();
        assert_eq!(mail.folder, "sentitems");
        let read = crate::parse::read(&mail.raw, None).unwrap();
        assert!(read.text.contains("Both files"), "{}", read.text);
        assert!(read.html.is_none_or(|html| html.contains("Both files")));
        assert!(!read.links.is_empty());
        let names: Vec<&str> = mail.files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(names, ["big.bin", "small.pdf"]);
        assert!(mail.files[0].data == big);
        assert_eq!(mail.files[1].data, b"%PDF-small");
        assert!(state.mails.iter().all(|mail| mail.folder != "drafts"));
    }

    // What the server won't take is said.
    server.state().trouble = Some(Trouble::Refused);
    device.send(&chat.id, "To nobody", Vec::new()).await;
    let events = chat
        .until("refused", |events| {
            matches!(events.last().unwrap().send_state, SendState::Failed { .. })
        })
        .await;
    let why = format!("{:?}", events.last().unwrap().send_state);
    assert!(why.contains("ErrorInvalidRecipients"), "{why}");
}

#[tokio::test]
async fn a_mail_cut_off_while_sending_isnt_sent_twice() {
    let server = Server::start().await;
    server.deliver("inbox", &from_ravi("1", "Lunch", &[], "Hungry?"));
    let device = device(&server).await;
    synced(&device).await;
    let mut chat = Chat::open(&device, "Lunch").await;
    let sent = |state: &State| state.ids("sentitems").len();

    // It was sent, which Sent shows.
    server.state().trouble = Some(Trouble::LostAfter);
    device.send(&chat.id, "One", Vec::new()).await;
    chat.until("sent after all", |events| {
        events.len() == 2 && events[1].send_state == SendState::Sent
    })
    .await;
    assert_eq!(sent(&server.state()), 1);

    // Its draft is still there: it wasn't, and goes out now.
    let text = written("Two");
    let mut shown = device
        .email()
        .preview(&chat.id, text.clone(), None)
        .await
        .unwrap();
    shown.recipients.bcc.push(person("mia@example.org"));
    server.state().trouble = Some(Trouble::LostBefore);
    device.confirm(&chat.id, text, Vec::new(), &shown).await;
    chat.until("sent at the second try", |events| {
        events.len() == 3 && events[2].send_state == SendState::Sent
    })
    .await;
    assert_eq!(sent(&server.state()), 2);
    assert!(server.state().ids("drafts").is_empty());
}

#[tokio::test]
async fn tokens_are_renewed_and_signing_in_again_helps() {
    let server = Server::start().await;
    server.deliver("inbox", &from_ravi("1", "Lunch", &[], "Hungry?"));
    let device = device(&server).await;
    synced(&device).await;

    // Microsoft ended one before its time.
    server.state().access = "another".to_owned();
    server.deliver("inbox", &from_ravi("2", "Dinner", &[], "Later?"));
    look(&device);
    device.chat("Dinner").await;

    // And now the whole sign-in.
    server.state().access = "yet another".to_owned();
    server.state().refresh = None;
    // It's tried a few times.
    let restart = &device.email().mailbox.wake.restart;
    for _ in 0..3 {
        restart.notify_one();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    device
        .is("signed out", |c| {
            matches!(c, ConnectionState::SignedOut { .. })
        })
        .await;

    // By someone else, that's no help.
    server.state().person.0 = "ravi@example.net".to_owned();
    let (other, callback) = sign_in(&server);
    let refused = device.email().sign_in_again(&other, &callback).await;
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("ravi@example.net")
    );
    server.state().person.0 = ME.to_owned();
    let (again, callback) = sign_in(&server);
    device
        .email()
        .sign_in_again(&again, &callback)
        .await
        .unwrap();
    device
        .is("connected", |c| *c == ConnectionState::Connected)
        .await;
    server.deliver("inbox", &from_ravi("3", "Tea", &[], "Now?"));
    look(&device);
    device.chat("Tea").await;

    // One mailbox isn't added twice.
    let (twice, callback) = sign_in(&server);
    let context = context();
    let twice = context.finish_microsoft(&device.registry, &twice, &callback, None);
    assert!(twice.await.is_err());
    assert_eq!(device.registry.list().len(), 1);
}

#[tokio::test]
async fn older_mail_comes_when_asked_for() {
    let server = Server::start().await;
    server.deliver_old("archive", &from_ravi("1", "Lunch", &[], "Hungry?"), 200);
    server.deliver_old("archive", &from_ravi("0", "Breakfast", &[], "Early?"), 300);
    server.deliver(
        "inbox",
        &from_ravi("2", "Re: Lunch", &["References: <1>"], "Well?"),
    );
    let device = device(&server).await;
    synced(&device).await;
    let mut chat = Chat::open(&device, "Lunch").await;
    chat.texts(&["Well?"]).await;
    assert!(chat.timeline.paginate_backwards(20).await.unwrap());
    chat.texts(&["Hungry?", "Well?"]).await;
    device.email().set_days(None).await.unwrap();
    device.chat("Breakfast").await;
    device.email().set_days(Some(30)).await.unwrap();
    device
        .chats("only the new one", |chats| chats.len() == 1)
        .await;
}
