//! CSV read back as threads: a round trip of an export's time-only threads, one undoable entry, and the limits.

use eventfull_core::{AnchorOwned, OnOwned, PUT_ITEMS_MAX, Place, TAGS_MAX, TEXT_BYTES_MAX, ThreadState, Tick};
use eventfull_export::{CSV_BYTES_MAX, CSV_COLUMNS_MAX, ImportError, RowError, Skipped, import_csv, read_csv};
use eventfull_store::{Store, StoreOptions, Thread, ThreadFilter};
use eventfull_view::comments::post_author;
use eventfull_view::edit::Editor;

use crate::sample::{self, ANA, BO, HOST, INA, csv_of, host_clock, post, span};

/// What of a thread a CSV carries.
type Carried = (Vec<AnchorOwned>, bool, Vec<(Option<String>, String, Vec<String>, Option<ThreadState>)>);

fn carried(store: &Store) -> Vec<Carried> {
    let threads = store.project().threads(&ThreadFilter::default());
    let post = |t: &Thread| {
        t.posts()
            .map(|p| (p.byline().map(str::to_owned), p.comment.text.clone(), p.comment.tags.clone(), p.comment.state))
            .collect()
    };
    threads.iter().map(|t| (t.anchors.clone(), t.is_resolved(), post(t))).collect()
}

/// Threads on a time, on a range and on the whole project, with replies, states, and texts and tags that need
/// quoting.
fn time_only() -> (tempfile::TempDir, Store) {
    let (dir, store) = sample::store();
    let at = |place| vec![AnchorOwned { clock: HOST, place, on: OnOwned::Time, run: None }];
    let a = post(
        &store,
        ANA,
        at(Place::At(Tick(-1_500_000_001))),
        None,
        "=1+1, \"quoted\"\nsecond line",
        &["a;b", "c\\d"],
        None,
    );
    let b = post(&store, BO, at(Place::Span(span(2, 3_000_000_000))), None, "'=kept", &["-x"], None);
    post(&store, BO, Vec::new(), Some(a), "+reply, ünïcode", &[], None);
    post(&store, ANA, Vec::new(), Some(b), "", &[], Some(ThreadState::Resolved));
    post(&store, ANA, Vec::new(), None, "@everyone: about the project", &[], None);
    (dir, store)
}

#[test]
fn an_exports_time_only_threads_import_as_the_same_threads() {
    let (_a, from) = time_only();
    let out = csv_of(&from, ThreadFilter::default());
    let (_b, to) = sample::store();
    let imported = import_csv(&to, INA, &host_clock(), out.as_bytes()).expect("imported");
    assert_eq!((imported.threads, imported.comments, imported.skipped), (3, 5, Skipped::default()));
    assert_eq!(carried(&to), carried(&from));
    assert_eq!(csv_of(&to, ThreadFilter::default()), out, "and exports as the same CSV");
    let threads = to.project().threads(&ThreadFilter::default());
    assert!(
        threads.iter().flat_map(Thread::posts).all(|p| p.author.id == INA.id),
        "the importer put every comment"
    );
}

#[test]
fn one_undo_takes_the_import_back_and_a_reopen_keeps_it() {
    let (_a, from) = time_only();
    let out = csv_of(&from, ThreadFilter::default());
    let (dir, to) = sample::store();
    let before = to.project().version();
    import_csv(&to, INA, &host_clock(), out.as_bytes()).expect("imported");
    assert_eq!(to.project().version(), before + 1, "one entry");
    let kept = carried(&to);
    to.close().expect("closed");
    let to = Store::open(&dir.path().join("p.wwt"), StoreOptions::deterministic()).expect("reopened");
    assert_eq!(carried(&to), kept);
    to.undo_as(INA).expect("undone");
    assert_eq!(carried(&to), []);
}

/// A comment of a batch edits like any other: the composer reads it at the entry that posted it.
#[test]
fn an_imported_comment_edits_in_the_composer() {
    let (_dir, store) = sample::store();
    import_csv(&store, INA, &host_clock(), b"thread,start_s,text,author\n1,1,first,Cy\n1,,second,Di\n").expect("imported");
    let mut view = sample::view(&store, ThreadFilter::default());
    let thread = view.threads().first().expect("one thread").thread();
    let reply = thread.replies.first().expect("one reply").id;
    "edited".clone_into(&mut view.compose_edit(reply).expect("a draft").text);
    view.post(&mut Editor::new(INA, HOST), &store).expect("posted");
    let thread = store.project().threads(&ThreadFilter::default()).remove(0);
    let reply = thread.replies.first().expect("one reply");
    assert_eq!((reply.comment.text.as_str(), reply.byline()), ("edited", Some("Di")), "the credit stays");

    let history = store.post_history(reply.id);
    let versions: Vec<_> = history.iter().map(|r| (r.version, r.comment.text.as_str())).collect();
    assert_eq!(
        versions.iter().map(|v| v.1).collect::<Vec<_>>(),
        ["second", "edited"],
        "the imported version is in the history"
    );
    assert_eq!(versions.first().map(|v| v.0), Some(reply.made));
    assert_eq!(post_author(reply), "Di", "the comments panel names the credit");
}

/// Threads on tracks and items stay out, with their replies; a CSV of a few columns reads.
#[test]
fn only_threads_on_time_are_read() {
    let csv = "thread,on,start_s,text,mood\n1,track,1,on a track,x\n1,,,its reply,x\n2,time,2.5,kept,x\n3,unplaced,,lost,x\n";
    let (threads, skipped) = read_csv(csv.as_bytes(), &host_clock()).expect("read");
    assert_eq!(skipped, Skipped { threads: 2, comments: 3 });
    let [kept] = threads.as_slice() else {
        panic!("one thread: {threads:?}")
    };
    assert_eq!(kept.place, Some(Place::At(Tick(2_500_000_000))));

    let plain = "\u{feff}Start_s,End_s,Text,Tags,Author\n1,2,hum,\" mains ; ;noise\",Cy\n3,3,click,,\n";
    let (threads, _) = read_csv(plain.as_bytes(), &host_clock()).expect("read");
    let places: Vec<_> = threads.iter().map(|t| t.place).collect();
    assert_eq!(
        places,
        [
            Some(Place::Span(span(1_000_000_000, 2_000_000_000))),
            Some(Place::At(Tick(3_000_000_000)))
        ]
    );
    let roots: Vec<_> = threads.iter().filter_map(|t| t.comments.first()).collect();
    let [hum, click] = roots.as_slice() else {
        panic!("two roots: {roots:?}")
    };
    assert_eq!(hum.comment.tags, ["mains", "noise"]);
    assert_eq!((hum.author.as_deref(), click.author.as_deref()), (Some("Cy"), None));
}

#[test]
fn a_row_that_does_not_read_is_refused_by_its_line_and_nothing_is_put() {
    let long = "x".repeat(TEXT_BYTES_MAX + 1);
    let tags = vec!["t"; TAGS_MAX + 1].join(";");
    let cases = [
        ("start_s,text\n1,a\nsoon,b\n".to_owned(), 3, RowError::Time),
        ("start_s,end_s,text\n2,1,a\n".to_owned(), 2, RowError::EndBeforeStart),
        ("start_s,text\n,a\n".to_owned(), 2, RowError::NoStart),
        ("start_s,text,state\n1,a,done\n".to_owned(), 2, RowError::State),
        (format!("start_s,text\n1,{long}\n"), 2, RowError::TextTooLong),
        (format!("start_s,text,tags\n1,a,{tags}\n"), 2, RowError::Tags),
        (format!("start_s,text,author\n1,a,{long}\n"), 2, RowError::AuthorTooLong),
    ];
    let (_dir, store) = sample::store();
    let before = store.project().version();
    for (csv, at, want) in cases {
        match import_csv(&store, INA, &host_clock(), csv.as_bytes()) {
            Err(ImportError::Row { line, why }) => assert_eq!((line, why), (at, want)),
            other => panic!("{want:?}: {other:?}"),
        }
    }
    assert_eq!(store.project().version(), before);
}

#[test]
fn a_csv_past_a_limit_or_without_a_column_is_refused() {
    let read = |csv: &str| read_csv(csv.as_bytes(), &host_clock());
    assert!(matches!(read(&" ".repeat(CSV_BYTES_MAX + 1)), Err(ImportError::TooLarge)));
    let wide = format!("start_s,text{}\n", ",c".repeat(CSV_COLUMNS_MAX - 1));
    assert!(matches!(read(&wide), Err(ImportError::TooManyColumns)));
    let tall = format!("start_s,text\n{}", "1,a\n".repeat(PUT_ITEMS_MAX + 1));
    assert!(matches!(read(&tall), Err(ImportError::TooManyRows)));
    assert!(matches!(read("start_s,note\n"), Err(ImportError::NoColumn("text"))));
    assert!(matches!(read("text\n"), Err(ImportError::NoColumn("start_s"))));
    assert!(matches!(read("start_s,text\n1\n"), Err(ImportError::Csv(_))));
    assert!(matches!(read_csv(b"start_s,text\n1,\xff\n", &host_clock()), Err(ImportError::Csv(_))));
}

/// The most rows, near the most bytes, are one entry the store takes and reads back.
#[test]
fn the_largest_import_is_one_entry() {
    let text = "y".repeat((CSV_BYTES_MAX - 16) / PUT_ITEMS_MAX - 8);
    let rows = (0..PUT_ITEMS_MAX).map(|n| format!("{n},{text}\n")).collect::<Vec<_>>().concat();
    let csv = format!("start_s,text\n{rows}");
    assert!(csv.len() <= CSV_BYTES_MAX && csv.len() > CSV_BYTES_MAX * 9 / 10, "{}", csv.len());
    let (dir, store) = sample::store();
    let imported = import_csv(&store, INA, &host_clock(), csv.as_bytes()).expect("imported");
    assert_eq!(imported.threads, PUT_ITEMS_MAX);
    store.close().expect("closed");
    let store = Store::open(&dir.path().join("p.wwt"), StoreOptions::deterministic()).expect("reopened");
    assert_eq!(store.project().threads(&ThreadFilter::default()).len(), PUT_ITEMS_MAX);
}
