use super::*;
#[test]
fn log_pages_address_masked_bytes_and_skip_excluded_examples_before_counting() {
    let log = "X\nERR retry batch 1\nERR retry batch 2\nERR discrepancy\n日本語";
    let args = json!({"exclude":["line-0","line-2"],"limit":1});
    let first = log_page("demo", log, &args).unwrap().body;
    assert_eq!(
        first["data"]["lines"],
        json!([{"id":"line-38","text":"ERR discrepancy\n"}])
    );
    assert_eq!(first["cursor"], "54");
    let last = log_page("demo", log, &json!({"cursor":"54","limit":1}))
        .unwrap()
        .body;
    assert_eq!(last["data"]["lines"][0]["text"], "日本語");
    assert_eq!(last["cursor"], "63");
    assert_eq!(last["data"]["eof"], true);
    let end = log_page("demo", log, &json!({"cursor":"63"})).unwrap().body;
    assert_eq!(end["data"]["lines"], json!([]));
    assert!(log_page("demo", log, &json!({"cursor":"55"})).is_err());
    assert!(log_page("demo", log, &json!({"exclude":["line-63"]})).is_err());
    let lower = log_page("demo", log, &json!({"query":"err"})).unwrap().body;
    assert_eq!(lower["data"]["lines"], json!([]));
}

fn log_page(id: &str, log: &str, args: &Value) -> Result<Reply, Reply> {
    Runner::new(&super::super::Config::default(), None).log_page(
        id,
        &mut Captured(log.into()),
        None,
        Instant::now() + std::time::Duration::from_secs(3),
        args,
    )
}
struct Chunks<'a>(&'a [(bool, &'a [u8])], usize);

impl LogSnapshot for Chunks<'_> {
    fn visit(&mut self, sink: &mut LogSink<'_>) -> io::Result<()> {
        for &(err, bytes) in self.0 {
            self.1 += 1;
            if !sink(err, bytes) {
                break;
            }
        }
        Ok(())
    }
}

#[test]
fn stream_boundaries_preserve_order_and_masked_offsets() {
    let masker = Arc::new(SecretMasker::from_pairs([("key", "long-secret-value")]).unwrap());
    let cfg = super::super::Config::default();
    let runner = Runner::new(&cfg, Some(&masker));
    let mut data = Chunks(
        &[
            (false, b"long-se"),
            (true, b"ERR\xff"),
            (false, b"cret-value\n\xe6"),
            (true, b"\n"),
            (false, b"\x97\xa5"),
        ],
        0,
    );
    let page = |data: &mut Chunks, args: Value| {
        runner
            .log_page(
                "demo",
                data,
                Some(&masker),
                Instant::now() + std::time::Duration::from_secs(3),
                &args,
            )
            .unwrap()
            .body
    };
    let first = page(&mut data, json!({"limit":1}));
    assert_eq!(
        first["data"]["lines"],
        json!([{"id":"line-0","text":"[secret:key]\n"}])
    );
    assert_eq!(first["data"]["eof"], false);
    let last = page(&mut data, json!({"limit":1,"cursor":first["cursor"]}));
    assert_eq!(
        last["data"]["lines"],
        json!([{"id":"line-13","text":"日ERR�\n"}])
    );
    assert_eq!(last["data"]["eof"], true);
    assert_eq!(last["cursor"], "23");
}

#[test]
fn a_complete_page_needs_only_one_byte_of_lookahead() {
    let mut data = Chunks(
        &[(false, b"first\n"), (false, b"s"), (false, b"econd\n")],
        0,
    );
    let page = Runner::new(&super::super::Config::default(), None)
        .log_page(
            "demo",
            &mut data,
            None,
            Instant::now() + std::time::Duration::from_secs(3),
            &json!({"limit":1}),
        )
        .unwrap();
    assert_eq!(data.1, 2);
    assert_eq!(page.body["data"]["eof"], false);
    let last = log_page("demo", "first\nsecond\n", &json!({"limit":2})).unwrap();
    assert_eq!(last.body["data"]["eof"], true);
    assert_eq!(last.body["cursor"], "13");
    assert!(log_page("demo", "first\n", &json!({"cursor":"7"})).is_err());
    assert!(log_page("demo", "first\n", &json!({"exclude":["line-2"]})).is_err());
}

#[test]
fn a_later_example_also_filters_the_first_page() {
    let text = "build log row 1\nnotes\nbuild log row 2\n";
    let page = log_page(
        "demo",
        text,
        &json!({"limit":1,"exclude":["line-22","line-22"]}),
    )
    .unwrap();
    assert_eq!(
        page.body["data"]["lines"],
        json!([{"id":"line-16","text":"notes\n"}])
    );
}
