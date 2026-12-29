//! Exercise the actual headless executable. Each process has a private library,
//! temporary directory and cache, so no running desktop app can receive calls.
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};

fn rpc(root: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_image-select"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .arg("--mcp")
        .env("IMAGE_SELECT_DATA_DIR", root)
        .env("TMPDIR", root)
        .env("TMP", root)
        .env("TEMP", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut batch = vec![
        json!({
            "jsonrpc":"2.0","id":0,"method":"initialize",
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1"}}
        }),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    ];
    for (index, (name, args)) in calls.iter().enumerate() {
        batch.push(json!({"jsonrpc":"2.0","id":index+1,"method":"tools/call",
            "params":{"name":name,"arguments":args}}));
    }
    writeln!(child.stdin.take().unwrap(), "{}", Value::Array(batch)).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let responses: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(responses.len(), calls.len() + 1);
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "image-select");
    assert_eq!(
        responses[0]["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    responses
        .into_iter()
        .skip(1)
        .enumerate()
        .map(|(index, v)| {
            assert_eq!(v["id"], index + 1);
            assert_eq!(v["result"]["isError"], false, "{}: {}", calls[index].0, v);
            let content = &v["result"]["content"];
            if calls[index].0 == "get_media_preview" {
                assert_eq!(content[1]["mimeType"], "image/jpeg");
                content[1]["data"].clone()
            } else {
                serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap()
            }
        })
        .collect()
}

#[test]
fn headless_rescan_after_restart_uses_the_new_raw_and_persists_edits() {
    let root = std::env::temp_dir().join(format!(
        "image-select-stdio-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let card = root.join("样片");
    fs::create_dir_all(&card).unwrap();
    let path = card.join("A.DNG");
    let replace = |color: u8| {
        let photo = image::RgbImage::from_fn(512, 384, |x, y| {
            let n = x
                .wrapping_mul(374761393)
                .wrapping_add(y.wrapping_mul(668265263));
            image::Rgb([color, (n >> 9) as u8, (n >> 15) as u8])
        });
        let mut data = vec![0u8; 64];
        image::codecs::jpeg::JpegEncoder::new(&mut data)
            .encode_image(&photo)
            .unwrap();
        assert!(data.len() > 30_064);
        data.resize(256 * 1024, 0);
        fs::write(&path, data).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_736_924_889))
            .unwrap();
    };
    let scan = ("scan_media", json!({"dir_path":card}));
    let preview = ("get_media_preview", json!({"path":path,"max_dim":320}));
    replace(0);
    let first = rpc(
        &root,
        &[("get_app_state", json!({})), scan.clone(), preview.clone()],
    );
    assert_eq!(first[0]["live_ui"]["connected"], false);
    let item = &first[1]["items"][0];
    replace(255);
    let second = rpc(
        &root,
        &[
            scan.clone(),
            preview,
            (
                "update_media_cull",
                json!({"dir_path":card,"sync_xmp":true,"updates":[{
                    "id":item["id"],"status":"keep","rating":5,"add_tags":["回归测试"]
                }]}),
            ),
        ],
    );
    let current = &second[0]["items"][0];
    for key in ["id", "file_size", "modified_ms"] {
        assert_eq!(current[key], item[key]);
    }
    assert_ne!(current["source_key"], item["source_key"]);
    assert!(first[2] != second[1], "RAW preview remained stale");
    assert_eq!(second[2]["mode"], "headless");
    assert!(card.join("A.xmp").is_file());
    let third = rpc(
        &root,
        &[
            scan,
            ("search_media", json!({"dir_path":card,"query":"回归测试"})),
        ],
    );
    assert_eq!(third[0]["items"][0]["rating"], 5);
    assert_eq!(third[1]["total"], 1);
    fs::remove_dir_all(root).unwrap();
}

fn rpc_raw(root: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_image-select"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .arg("--mcp")
        .env("IMAGE_SELECT_DATA_DIR", root)
        .env("TMPDIR", root)
        .env("TMP", root)
        .env("TEMP", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut batch = vec![json!({
        "jsonrpc":"2.0","id":0,"method":"initialize",
        "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1"}}
    })];
    for (index, (name, args)) in calls.iter().enumerate() {
        batch.push(json!({"jsonrpc":"2.0","id":index+1,"method":"tools/call",
            "params":{"name":name,"arguments":args}}));
    }
    writeln!(child.stdin.take().unwrap(), "{}", Value::Array(batch)).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let responses: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(responses.len(), calls.len() + 1);
    responses.into_iter().skip(1).collect()
}

#[test]
fn b1_b12_b13_stdio_strict_validation_dedup_and_first_search() {
    let root = std::env::temp_dir().join(format!(
        "image-select-stdio-b1-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let shoot = root.join("shoot");
    let target = root.join("out");
    fs::create_dir_all(&shoot).unwrap();

    for name in ["IMG_1.JPG", "IMG_2.JPG"] {
        let img = image::RgbImage::from_pixel(64, 64, image::Rgb([120, 140, 160]));
        img.save(shoot.join(name)).unwrap();
    }
    let xmp_orig = "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"5\"/></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>";
    fs::write(shoot.join("IMG_1.xmp"), xmp_orig).unwrap();
    fs::write(shoot.join("IMG_2.xmp"), xmp_orig).unwrap();
    let img1_bytes = fs::read(shoot.join("IMG_1.JPG")).unwrap();
    let img2_bytes = fs::read(shoot.join("IMG_2.JPG")).unwrap();

    // B1: wrong-typed safety parameters MUST return isError=true without touching source or target.
    let bad_calls = rpc_raw(
        &root,
        &[
            ("extract_kept_files", json!({"dir_path": shoot, "target_dir": target, "mode": "move", "dry_run": "true"})),
            ("extract_kept_files", json!({"dir_path": shoot, "target_dir": target, "mode": "move", "item_ids": "only_one"})),
            ("extract_kept_files", json!({"dir_path": shoot, "target_dir": target, "mode": "move", "item_ids": null})),
            ("extract_kept_files", json!({"dir_path": shoot, "target_dir": target, "mode": "move", "item_ids": ["id", 123]})),
            ("extract_kept_files", json!({"dir_path": 123, "target_dir": target})),
            ("extract_kept_files", json!({"dir_path": shoot, "target_dir": 456})),
            ("extract_kept_files", json!({"dir_path": shoot, "target_dir": target, "raw_option": 789})),
            ("update_media_cull", json!({"dir_path": shoot, "sync_xmp": "false", "updates": []})),
        ],
    );
    for (i, resp) in bad_calls.iter().enumerate() {
        assert_eq!(resp["result"]["isError"], true, "call {i} should fail: {resp}");
    }
    assert!(!target.exists(), "target must not be created on invalid extract calls");
    assert_eq!(fs::read(shoot.join("IMG_1.JPG")).unwrap(), img1_bytes);
    assert_eq!(fs::read(shoot.join("IMG_2.JPG")).unwrap(), img2_bytes);
    assert_eq!(fs::read_to_string(shoot.join("IMG_1.xmp")).unwrap(), xmp_orig);
    assert_eq!(fs::read_to_string(shoot.join("IMG_2.xmp")).unwrap(), xmp_orig);

    // Legal dry_run=true and explicit item_ids=[] leave files intact; duplicate IDs merge sequentially (B12).
    let scan = rpc(&root, &[("scan_media", json!({"dir_path": shoot}))]);
    let id1 = scan[0]["items"][0]["id"].as_str().unwrap().to_string();
    let res = rpc(
        &root,
        &[
            ("extract_kept_files", json!({"dir_path": shoot, "target_dir": target, "mode": "move", "dry_run": true})),
            ("extract_kept_files", json!({"dir_path": shoot, "target_dir": target, "mode": "move", "item_ids": []})),
            ("update_media_cull", json!({"dir_path": shoot, "sync_xmp": false, "updates": [
                {"id": id1, "rating": 5},
                {"id": id1, "add_tags": ["海边"]},
                {"id": "missing_id", "rating": 1},
                {"id": "missing_id", "status": "keep"}
            ]})),
            ("extract_kept_files", json!({"dir_path": shoot, "target_dir": target, "mode": "move", "dry_run": false, "item_ids": [id1]})),
        ],
    );
    assert_eq!(res[0]["would_extract_groups"], 2);
    assert_eq!(res[1]["extracted_images"], 0);
    assert_eq!(res[2]["updated"], 1);
    assert_eq!(res[2]["updated_ids"].as_array().unwrap().len(), 1);
    assert_eq!(res[2]["unknown_ids"].as_array().unwrap().len(), 1);
    assert_eq!(res[3]["extracted_images"], 1);
    assert!(shoot.join("IMG_2.JPG").is_file(), "second kept item must remain untouched");
    assert!(target.join("IMG_1.JPG").is_file());

    // B13: brand-new directory with multi-word cross-field search hits after scan-before-FTS.
    let fresh = root.join("fresh_search");
    fs::create_dir_all(&fresh).unwrap();
    image::RgbImage::from_pixel(32, 32, image::Rgb([10, 20, 30])).save(fresh.join("PORTRAIT_01.JPG")).unwrap();
    fs::write(
        fresh.join("PORTRAIT_01.xmp"),
        "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmp:Rating=\"4\"><dc:subject><rdf:Bag><rdf:li>海边日落</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>",
    ).unwrap();
    let searched = rpc(&root, &[("search_media", json!({"dir_path": fresh, "query": "PORTRAIT_01 海边日落"}))]);
    assert_eq!(searched[0]["total"], 1);

    let _ = fs::remove_dir_all(root);
}
