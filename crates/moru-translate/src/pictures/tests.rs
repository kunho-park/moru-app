use std::sync::Mutex;

use moru_core::world::PICTURES;
use moru_llm::{Message, UserContent};
use serde_json::json;

use super::*;
use crate::job::{JobOptions, JobRecord, JobState, PauseReason, UsageTotals};
use crate::model::{Outcome, Reply, ScriptedModel};
use crate::prompt::Messages;

/// Where the letters of a picture are, in its pixels.
const LETTERS: [u32; 4] = [40, 40, 116, 60];

/// White, with six black letters on it when it has words.
fn picture(id: &str, words: bool) -> Drawn {
    let (width, height) = (240, 120);
    let [left, top, right, bottom] = LETTERS;
    let black = |x: u32, y: u32| {
        words && (left..right).contains(&x) && (top..bottom).contains(&y) && (x - left) % 13 < 11
    };
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
    let pixels = pixels.map(|(x, y)| match black(x, y) {
        true => [0, 0, 0, 255],
        false => [255; 4],
    });
    let mut image = Image {
        width,
        height,
        pixels: pixels.collect(),
    };
    // No two are the same picture.
    for (pixel, letter) in image.pixels.iter_mut().zip(id.bytes()) {
        *pixel = [255, 255, letter, 255];
    }
    Drawn {
        id: id.into(),
        file: PICTURES.into(),
        key: id.into(),
        also: Vec::new(),
        width,
        height,
        image: Arc::new(move || image.clone()),
        coarse: true,
        place: "on the walls of the map \"Mill\"".into(),
        shown: Vec::new(),
    }
}

fn thousandths() -> [f32; 4] {
    let [left, top, right, bottom] = LETTERS.map(|end| end as f32 * 1000.0);
    [left / 240.0, top / 120.0, right / 240.0, bottom / 120.0]
}

fn piece(text: &str, bounds: impl Serialize) -> Value {
    json!({"text": text, "box": bounds, "angle": 0, "align": "center", "role": "words",
        "face": "sans", "weight": "bold", "color": "#000000", "outline": null, "depth": null})
}

fn answer(pieces: &[Value]) -> Reply {
    Reply::text(json!({"about": "a sign", "pieces": pieces}).to_string())
}

fn job(root: &Path, id: &str) -> JobDir {
    let record = JobRecord {
        id: id.into(),
        modpack: "/maps/mill".into(),
        source: "en_us".into(),
        target: "ko_kr".into(),
        model: "test/eye".into(),
        options: JobOptions::default(),
        state: JobState::Running,
        pause: None,
        usage: UsageTotals::default(),
        created_ms: 0,
        updated_ms: 0,
    };
    let job = JobDir::create(root, record).unwrap();
    job.checkpoint.start(json!({})).unwrap();
    job
}

async fn look(
    job: &JobDir,
    drawn: &[Drawn],
    store: Option<&Path>,
    model: &ScriptedModel,
) -> Result<Readings, Pause> {
    let (control, transport) = (JobControl::new(), TransportPolicy::default());
    let drawn: Vec<&Drawn> = drawn.iter().collect();
    let run = PicturesRun {
        drawn: &drawn,
        store,
        models: &[model],
        control: &control,
        events: &|_| {},
        transport: &transport,
    };
    read(job, run).await
}

/// Reads pictures as `answer` says, and their words cut out the same way.
fn eye(answer: impl Fn(&Messages) -> Reply + Send + Sync + 'static) -> ScriptedModel {
    let last = Mutex::new(Vec::new());
    ScriptedModel::new("test/eye", move |messages: &Messages| {
        if !messages.user.ends_with(" cut-outs.") {
            let reply = answer(messages);
            if let Some(words) = words_of(&reply) {
                *last.lock().unwrap() = words;
            }
            return reply;
        }
        let words = last.lock().unwrap();
        let words = words.iter().enumerate();
        let words: Map<String, Value> = words
            .map(|(at, text)| ((at + 1).to_string(), json!(text)))
            .collect();
        Reply::text(Value::Object(words).to_string())
    })
    .seeing()
}

fn words_of(reply: &Reply) -> Option<Vec<String>> {
    let Outcome::Text(answer) = &reply.outcome else {
        return None;
    };
    let answer: Value = serde_json::from_str(answer).ok()?;
    let pieces = answer.get("pieces")?.as_array()?.iter();
    let words = pieces.filter(|piece| piece["role"] == "words");
    Some(
        words
            .map(|piece| piece["text"].as_str().unwrap().to_owned())
            .collect(),
    )
}

/// What a model was asked about whole pictures, not about cut-outs.
fn looks_at(model: &ScriptedModel) -> usize {
    let requests = model.requests().into_iter();
    let cutouts =
        |request: &moru_llm::Request| format!("{:?}", request.messages).contains(" cut-outs.");
    requests.filter(|request| !cutouts(request)).count()
}

#[tokio::test]
async fn words_in_a_picture_become_rows_and_are_read_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("pictures");
    let first = job(dir.path(), "first");
    let model = eye(|messages| {
        assert_eq!(messages.user, "A picture on the walls of the map \"Mill\".");
        assert!(
            messages.system.contains("into Korean"),
            "{}",
            messages.system
        );
        let mut logo = piece("MILL", thousandths());
        logo["role"] = json!("title");
        let mut korean = piece("방앗간", thousandths());
        korean["weight"] = json!("a weight nobody knows");
        answer(&[piece("Grain for\nsale", thousandths()), logo, korean])
    });
    let read = look(&first, &[picture("aa", true)], Some(&store), &model)
        .await
        .unwrap();
    let [Message::User(UserContent::Parts(parts))] = &model.requests()[0].messages[..] else {
        panic!("one message with the picture");
    };
    assert!(matches!(&parts[1], Part::Image { mime_type, .. } if mime_type == "image/png"));

    // The logo stays, and what is Korean already counts as translated.
    let files = read.files("en_us", "ko_kr");
    let [file] = &files[..] else {
        panic!("one list of rows");
    };
    assert_eq!(file.path, PICTURES);
    let rows: Vec<(&str, &str)> = file
        .source
        .iter()
        .map(|(key, text)| (key.as_str(), text.as_str()))
        .collect();
    assert_eq!(
        rows,
        [("aa.0_text", "Grain for\nsale"), ("aa.2_text", "방앗간")]
    );
    assert_eq!(file.existing.get("aa.2_text").unwrap(), "방앗간");
    let [scene] = &read.scenes("ko_kr")[..] else {
        panic!("one picture, one scene");
    };
    assert!(
        scene
            .about
            .starts_with("Lettering in one picture (a sign) on the walls of the map \"Mill\".")
    );
    assert_eq!(scene.rows.len(), scene.notes.len());
    assert!(scene.notes[0].starts_with("room for "), "{:?}", scene.notes);
    // What the drawing gets: a text for each piece that has one.
    let texts = read.read["aa"].texts(|key| (key == "aa.0_text").then_some("곡식\n팔아요"));
    assert_eq!(texts, [Some("곡식\n팔아요"), None, None]);

    // Neither this job nor the next one with the same picture asks again.
    let silent = eye(|_| panic!("it was read before"));
    let again = look(&first, &[picture("aa", true)], None, &silent)
        .await
        .unwrap();
    assert_eq!(again, read);
    let next = job(dir.path(), "next");
    let again = look(&next, &[picture("aa", true)], Some(&store), &silent)
        .await
        .unwrap();
    assert_eq!(again, read);
    assert_eq!(Readings::load(&next).unwrap(), read);
    assert_eq!(
        unread(
            Some(&next),
            &[picture("aa", true), picture("bb", true)],
            None
        ),
        1
    );
}

/// Pixels of the picture it got, parts of one, the top before the left.
#[tokio::test]
async fn a_box_is_understood_however_a_model_counts() {
    let dir = tempfile::tempdir().unwrap();
    let [left, top, right, bottom] = thousandths();
    // It gets the picture four times as large.
    let pixels = LETTERS.map(|end| end * 4);
    let boxes = [
        json!([left, top, right, bottom]),
        json!(pixels),
        json!([left / 1000.0, top / 1000.0, right / 1000.0, bottom / 1000.0]),
        json!([top, left, bottom, right]),
        json!([
            right.to_string(),
            bottom.to_string(),
            left.to_string(),
            top.to_string()
        ]),
    ];
    for (at, bounds) in boxes.into_iter().enumerate() {
        let job = job(dir.path(), &format!("box{at}"));
        let shown = bounds.clone();
        // One more far to the right, so that pixels are not taken for thousandths.
        let far = [3600.0, 1200.0, 3700.0, 1300.0];
        let model = eye(move |_| {
            let mut pieces = vec![piece("Grain", bounds.clone())];
            if at == 1 {
                pieces.push(piece("nothing there", far));
            }
            answer(&pieces)
        });
        let read = look(&job, &[picture("aa", true)], None, &model)
            .await
            .unwrap();
        let [found] = &read.read["aa"].reading.pieces[..] else {
            panic!("{shown}: one piece is there");
        };
        for (is, should) in found.bounds.into_iter().zip(thousandths()) {
            assert!((is - should).abs() < 9.0, "{shown}: {:?}", found.bounds);
        }
    }
}

#[tokio::test]
async fn an_answer_that_is_no_reading_is_asked_for_once_more() {
    let dir = tempfile::tempdir().unwrap();
    let answers = Mutex::new(vec![
        answer(&[piece("Grain", thousandths())]),
        Reply::text("I see a sign."),
    ]);
    let model = eye(move |_| answers.lock().unwrap().pop().unwrap());
    let read = look(
        &job(dir.path(), "twice"),
        &[picture("aa", true)],
        None,
        &model,
    )
    .await
    .unwrap();
    assert_eq!(read.read["aa"].reading.pieces.len(), 1);

    // Then it stays as it is, and the next run tries again.
    let nothing = eye(|_| Reply::text("I see a sign."));
    let mute = job(dir.path(), "mute");
    let read = look(&mute, &[picture("aa", true)], None, &nothing)
        .await
        .unwrap();
    assert_eq!(
        (read.read.len(), &read.unread[..]),
        (0, &["aa".to_owned()][..])
    );
    assert_eq!(looks_at(&nothing), 2);
    let read = look(&mute, &[picture("aa", true)], None, &eye(|_| answer(&[])))
        .await
        .unwrap();
    assert!(read.unread.is_empty() && read.read["aa"].reading.pieces.is_empty());
}

#[tokio::test]
async fn a_model_that_reads_only_text_leaves_the_pictures() {
    let dir = tempfile::tempdir().unwrap();
    let blind = ScriptedModel::new("test/blind", |_| panic!("it can't see"));
    let job = job(dir.path(), "blind");
    let read = look(&job, &[picture("aa", true)], None, &blind)
        .await
        .unwrap();
    assert_eq!(read.unread, ["aa"]);
    assert!(read.files("en_us", "ko_kr").is_empty());
}

/// `picture` hung into a frame that is wider by clear cells on both sides.
fn framed(id: &str, inner: &Drawn) -> Drawn {
    let image = (inner.image)();
    let width = image.width + 64;
    let clear = std::iter::repeat_n([0; 4], 32);
    let rows = image.pixels.chunks(image.width as usize);
    let image = Image {
        width,
        height: image.height,
        pixels: rows
            .flat_map(|row| {
                clear
                    .clone()
                    .chain(row.iter().copied())
                    .chain(clear.clone())
            })
            .collect(),
    };
    Drawn {
        id: id.into(),
        key: id.into(),
        width,
        image: Arc::new(move || image.clone()),
        ..inner.clone()
    }
}

#[tokio::test]
async fn the_same_picture_in_two_frames_is_read_and_translated_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("pictures");
    let first = picture("aa", true);
    let drawn = [first.clone(), framed("bb", &first), picture("cc", false)];
    let model = eye(|_| answer(&[piece("Grain", thousandths())]));
    let same = job(dir.path(), "same");
    let read = look(&same, &drawn, Some(&store), &model).await.unwrap();
    // The third has no letters where the answer says, and is asked about twice.
    assert_eq!(looks_at(&model), 1 + 2);
    assert_eq!(read.read.keys().collect::<Vec<_>>(), ["aa", "bb", "cc"]);

    let [file] = &read.files("en_us", "ko_kr")[..] else {
        panic!("one list of rows");
    };
    assert_eq!(file.source.keys().collect::<Vec<_>>(), ["aa.0_text"]);
    let pixels = |id: &str| -> Vec<f32> {
        let read = &read.read[id];
        let [left, top, right, bottom] = read.reading.pieces[0].bounds;
        let (x, y) = (read.width as f32 / 1000.0, read.height as f32 / 1000.0);
        vec![left * x, top * y, right * x, bottom * y]
    };
    for ((a, b), moved) in pixels("aa")
        .iter()
        .zip(pixels("bb"))
        .zip([32.0, 0.0, 32.0, 0.0])
    {
        assert!((a + moved - b).abs() < 0.01, "{a} {b}");
    }

    // A job that takes the reading from an earlier one shares it as well.
    let silent = eye(|_| panic!("it was read before"));
    let next = job(dir.path(), "next");
    let again = look(&next, &drawn, Some(&store), &silent).await.unwrap();
    assert_eq!(again, read);
}

/// Draws a grey bar for the letters of the pictures in `job`, and says which.
struct Bars(Vec<Drawn>, Arc<Mutex<Vec<String>>>);

impl Redraw for Bars {
    fn redrawn(&mut self, id: &str, texts: &HashMap<&str, &str>) -> Option<(Image, Vec<String>)> {
        let text = texts.get(format!("{id}.0_text").as_str())?;
        self.1.lock().unwrap().push(format!("{id}: {text}"));
        let mut image = (self.0.iter().find(|drawn| drawn.id == id)?.image)();
        image.pixels[..100].fill([99, 99, 99, 255]);
        Some((image, vec![format!("{id}.1_text")]))
    }
}

/// The readings of `job` after its new pictures were looked at, and which
/// were drawn for that.
async fn proven(
    job: &JobDir,
    drawn: &[Drawn],
    store: Option<&Path>,
    texts: &[(&str, &str)],
    model: &ScriptedModel,
) -> (Readings, Vec<String>) {
    let (control, transport) = (JobControl::new(), TransportPolicy::default());
    let log = Arc::new(Mutex::new(Vec::new()));
    let open = |_: &JobDir, _: Readings| -> Result<Box<dyn Redraw>, String> {
        Ok(Box::new(Bars(drawn.to_vec(), log.clone())))
    };
    let run = ProofRun {
        drawn,
        store,
        open: &open,
        models: &[model],
        control: &control,
        events: &|_| {},
        transport: &transport,
    };
    let texts = texts.iter().copied().collect();
    prove(job, run, Readings::load(job).unwrap(), &texts).await;
    let log = log.lock().unwrap().clone();
    (Readings::load(job).unwrap(), log)
}

#[tokio::test]
async fn a_picture_that_came_out_wrong_stays_and_is_read_anew_next_time() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("pictures");
    let drawn = ["aa", "bb", "cc"].map(|id| picture(id, true));
    let job = job(dir.path(), "proof");
    // The second piece is one the drawing leaves out.
    let [left, top, right, bottom] = thousandths();
    let middle = left + (right - left) * 0.513;
    let two = [
        piece("Grain", [left, top, middle, bottom]),
        piece("Grain", [middle, top, right, bottom]),
    ];
    let reader = eye(move |_| answer(&two));
    look(&job, &drawn, Some(&store), &reader).await.unwrap();

    let texts = [
        ("aa.0_text", "곡식"),
        ("aa.1_text", "안 그려진 말"),
        ("bb.0_text", "낟알"),
    ];
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    let looks = eye(move |messages| {
        assert_eq!(
            messages.user,
            "A picture on the walls of the map \"Mill\". Replaced: \"Grain\"."
        );
        *count.lock().unwrap() += 1;
        Reply::text(r#"{"reads": ["곡식"], "left": [], "lost": []}"#)
    });
    let (read, log) = proven(&job, &drawn, Some(&store), &texts, &looks).await;
    assert_eq!(log, ["aa: 곡식", "bb: 낟알"]);
    let spoiled =
        |read: &Readings| -> Vec<String> { read.spoiled().map(|(id, _)| id.to_owned()).collect() };
    assert_eq!(spoiled(&read), ["bb"]);
    // Only with the text it was looked at with.
    let bb = &read.read["bb"];
    assert_eq!(bb.reading.pieces.len(), 2);
    assert!(bb.spoiled_by(&[Some("낟알"), None]) && !bb.spoiled_by(&[Some("곡식"), None]));
    // What is known is not looked at again.
    let (again, log) = proven(&job, &drawn, Some(&store), &texts, &looks).await;
    assert_eq!((again, log.len()), (read, 0));
    assert_eq!(*asked.lock().unwrap(), 2);

    // The next run reads that one again, and nothing else.
    assert_eq!(unread(Some(&job), &drawn, Some(&store)), 1);
    let reader = eye(|_| answer(&[piece("Grains", thousandths())]));
    let read = look(&job, &drawn, Some(&store), &reader).await.unwrap();
    assert_eq!(looks_at(&reader), 1);
    assert_eq!(read.read["bb"].reading.pieces[0].text, "Grains");
    assert_eq!(read.read.keys().collect::<Vec<_>>(), ["aa", "bb", "cc"]);
    assert!(spoiled(&read).is_empty());
}

#[tokio::test]
async fn a_look_that_tells_nothing_spoils_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let drawn = [picture("aa", true)];
    let texts = [("aa.0_text", "곡식")];
    let answers = [
        Reply::text("It looks fine."),
        Reply::error(Some(400), "image input is not supported"),
        Reply::error(
            Some(429),
            "insufficient_quota: You exceeded your current quota",
        ),
    ];
    for (n, reply) in answers.into_iter().enumerate() {
        let job = job(dir.path(), &format!("mute-{n}"));
        let reader = eye(|_| answer(&[piece("Grain", thousandths())]));
        let read = look(&job, &drawn, None, &reader).await.unwrap();
        let mute = eye(move |_| reply.clone());
        assert_eq!(proven(&job, &drawn, None, &texts, &mute).await.0, read);
    }
    // A model that reads only words isn't asked.
    let job = job(dir.path(), "mute-0");
    let blind = ScriptedModel::new("test/blind", |_| panic!("it can't see"));
    proven(&job, &drawn, None, &texts, &blind).await;
}

#[tokio::test]
async fn sheets_tell_which_of_many_pictures_have_words() {
    let dir = tempfile::tempdir().unwrap();
    let job = job(dir.path(), "many");
    let drawn: Vec<Drawn> = (0..45)
        .map(|n| picture(&format!("p{n:02}"), [4, 13].contains(&(n % 20))))
        .collect();
    let model = eye(|messages| match messages.user.as_str() {
        // The second sheet has the pictures from the 21st on.
        "20 pictures." => Reply::text(r#"{"words": [5, 14]}"#),
        "5 pictures." => Reply::text("no idea"),
        _ => answer(&[piece("Grain", thousandths())]),
    });
    let read = look(&job, &drawn, None, &model).await.unwrap();
    assert_eq!(read.read.len(), 45);
    let order: Vec<&String> = read.read.keys().collect();
    assert!(order.is_sorted());
    // Three sheets, the pictures two of them name, and all five of the one
    // nobody could read: a piece that is not there is asked about twice.
    assert_eq!(looks_at(&model), 3 + 4 + (1 + 4 * 2));
    let words = read
        .read
        .values()
        .filter(|read| !read.reading.pieces.is_empty());
    assert_eq!(words.count(), 5);
}

#[tokio::test]
async fn a_run_out_of_quota_keeps_what_it_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = job(dir.path(), "quota");
    job.record.options.max_concurrent = 1;
    let asked = Mutex::new(0);
    let model = eye(move |_| {
        let mut asked = asked.lock().unwrap();
        *asked += 1;
        match *asked {
            1 => answer(&[piece("Grain", thousandths())]),
            _ => Reply::error(
                Some(429),
                "insufficient_quota: You exceeded your current quota",
            ),
        }
    });
    let drawn = [picture("aa", true), picture("bb", true)];
    let pause = look(&job, &drawn, None, &model).await.unwrap_err();
    assert_eq!(pause.reason, PauseReason::Credit, "{pause:?}");
    let kept = Readings::load(&job).unwrap();
    assert_eq!(kept.read.keys().collect::<Vec<_>>(), ["aa"]);
    assert_eq!(kept.unread, ["bb"]);
}

#[tokio::test(start_paused = true)]
async fn a_server_that_takes_no_pictures_is_asked_a_few_times_and_the_job_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let drawn: Vec<Drawn> = (0..9).map(|n| picture(&format!("p{n}"), true)).collect();
    let refusals = [
        (Some(500), "Internal server error"),
        (Some(400), "image input is not supported"),
        (Some(404), "No endpoints found that support image input"),
        (Some(413), "Request Entity Too Large"),
    ];
    for (n, (status, said)) in refusals.into_iter().enumerate() {
        let mut job = job(dir.path(), &format!("refused-{n}"));
        job.record.options.max_concurrent = 2;
        let model = eye(move |_| Reply::error(status, said));
        let read = look(&job, &drawn, None, &model).await;
        let read = read.unwrap_or_else(|pause| panic!("{said}: {pause:?}"));
        assert_eq!((read.read.len(), read.unread.len()), (0, 9), "{said}");
        let asked = looks_at(&model);
        assert!(
            (GIVE_UP_AFTER..=GIVE_UP_AFTER + 1).contains(&asked),
            "{said}: {asked}"
        );
    }
}

#[tokio::test]
async fn pictures_that_say_nothing_do_not_end_the_reading_of_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = job(dir.path(), "some");
    job.record.options.max_concurrent = 1;
    let drawn: Vec<Drawn> = (0..9).map(|n| picture(&format!("p{n}"), true)).collect();
    // Every third can be read.
    let asked = Mutex::new(0);
    let model = eye(move |_| {
        let mut asked = asked.lock().unwrap();
        *asked += 1;
        match *asked % 5 {
            0 => answer(&[piece("Grain", thousandths())]),
            _ => Reply::text("no idea"),
        }
    });
    let read = look(&job, &drawn, None, &model).await.unwrap();
    assert_eq!((read.read.len(), read.unread.len()), (3, 6));
}

/// The words that stay of a picture that says `drawn`, when its cut-outs are
/// read as `looks`, one after the other.
async fn agreed(drawn: &str, looks: &[&str]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let job = job(dir.path(), "agreed");
    let mut looks: Vec<String> = looks.iter().rev().map(|look| (*look).to_owned()).collect();
    let first = answer(&[piece(drawn, thousandths())]);
    let looks = Mutex::new(std::mem::take(&mut looks));
    let model = ScriptedModel::new("test/eye", move |messages: &Messages| {
        match messages.user.as_str() {
            "1 cut-outs." => {
                let look = looks.lock().unwrap().pop().expect("no more looks");
                Reply::text(json!({"1": look}).to_string())
            }
            _ => first.clone(),
        }
    })
    .seeing();
    let read = look(&job, &[picture("aa", true)], None, &model)
        .await
        .unwrap();
    let pieces = &read.read["aa"].reading.pieces;
    pieces.iter().map(|piece| piece.text.clone()).collect()
}

#[tokio::test]
async fn only_what_two_looks_agree_on_is_translated() {
    // Signs are read better in the cut-out, and the lines are the picture's.
    assert_eq!(
        agreed("RESETLEVEL now", &["RESET:LEVEL now"]).await,
        ["RESET:LEVEL now"]
    );
    assert_eq!(agreed("Kill\nDill", &["Kill Dill"]).await, ["Kill\nDill"]);
    // Two against one, whichever it is.
    assert_eq!(
        agreed("Kell Dell", &["Kill Dill", "KILL DILL"]).await,
        ["KILL DILL"]
    );
    assert_eq!(
        agreed("Kill Dill", &["Kell Dill", "Kill Dill"]).await,
        ["Kill Dill"]
    );
    // Three readings are none.
    assert!(
        agreed("Kell Dell", &["Kill Dell", "Kill Dill"])
            .await
            .is_empty()
    );
}
