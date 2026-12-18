use adb_manager_core::protocol::{self, ShellEvent};
use adb_manager_core::testkit;

#[test]
fn parses_devices_l_payload() {
    let payload = "R5CR\tdevice product:beyond1q model:SM_G973U device:beyond1q transport_id:3\n192.168.1.9:5555\tdevice product:x model:Y transport_id:4\nemulator-5554\toffline\nabc\tno permissions (user in plugdev group); see [http://developer.android.com/tools/device.html] usb:1-2 transport_id:5\nadb-xyz._adb-tls-connect._tcp\tdevice\n";
    let devs = protocol::parse_devices_l(payload);
    assert_eq!(devs.len(), 5);
    assert_eq!(devs[0].connection, "usb");
    assert_eq!(devs[0].transport_id, Some(3));
    assert_eq!(devs[1].connection, "network");
    assert_eq!(devs[2].connection, "emulator");
    assert_eq!(devs[2].state, "offline");
    assert_eq!(devs[3].state, "no permissions");
    assert_eq!(devs[3].transport_id, Some(5));
    assert_eq!(devs[4].connection, "network");
}

#[tokio::test]
async fn adb_protocol_end_to_end() {
    let fake = testkit::start_fake_adb(0).await.expect("fake adb");
    std::env::set_var("ANDROID_ADB_SERVER_PORT", fake.port.to_string());

    // Host queries
    assert_eq!(protocol::server_version().await.unwrap(), "0029");

    let devices = protocol::list_devices().await.unwrap();
    assert_eq!(devices.len(), 2);
    let d = &devices[0];
    assert_eq!(d.serial, "FAKE123");
    assert_eq!(d.state, "device");
    assert_eq!(d.model.as_deref(), Some("Pixel_7"));
    assert_eq!(d.transport_id, Some(1));
    assert_eq!(d.connection, "usb");
    assert_eq!(devices[1].state, "unauthorized");

    // Device tracking pushes a snapshot
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let tracker = tokio::spawn(async move {
        let _ = protocol::track_devices(move |devs| {
            let _ = tx.try_send(devs);
        })
        .await;
    });
    let snapshot = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.len(), 2);
    tracker.abort();

    // Wireless host services
    assert!(protocol::connect_network("10.0.0.5:5555")
        .await
        .unwrap()
        .starts_with("connected"));
    assert!(protocol::disconnect_network("10.0.0.5:5555")
        .await
        .unwrap()
        .starts_with("disconnected"));
    assert!(protocol::pair_network("10.0.0.5:37000", "123456")
        .await
        .unwrap()
        .contains("Successfully paired"));

    // shell,v2 raw commands with exit codes and stderr separation
    let out = protocol::run_command("FAKE123", "pm list packages -f -3")
        .await
        .unwrap();
    assert_eq!(out.exit, 0);
    assert!(out.stdout.contains("com.example.app"));
    assert!(out.stdout.contains("com.other"));

    let out = protocol::run_command("FAKE123", "pm uninstall com.system.locked")
        .await
        .unwrap();
    assert_eq!(out.exit, 1);
    assert!(out.stdout.contains("Failure"));

    let out = protocol::run_command("FAKE123", "getprop ro.product.model")
        .await
        .unwrap();
    assert!(out.stdout.contains("Pixel 7"));

    // Older device: shell v2 rejected, legacy shell: fallback used
    let out = protocol::run_command("OLDSER", "echo hi").await.unwrap();
    assert_eq!(out.stdout.trim(), "legacy output: echo hi");

    // Interactive PTY shell: resize, stdin echo, exit code
    let session = protocol::ShellSession::open("FAKE123", true, "xterm-256color")
        .await
        .unwrap();
    assert!(session.v2 && session.pty);
    let (mut rd, mut wr) = session.split();
    wr.resize(40, 100).await.unwrap();
    wr.send_stdin(b"ls\r").await.unwrap();
    let mut got = Vec::new();
    loop {
        match rd.next().await.unwrap() {
            ShellEvent::Stdout(data) => {
                got.extend_from_slice(&data);
                if got.windows(3).any(|w| w == b"ls\r") {
                    break;
                }
            }
            ShellEvent::Stderr(_) => {}
            ShellEvent::Exit(_) | ShellEvent::Closed => panic!("unexpected early end"),
        }
    }
    assert!(String::from_utf8_lossy(&got).contains("welcome to fake shell"));
    wr.close_stdin().await.unwrap();
    match rd.next().await.unwrap() {
        ShellEvent::Exit(code) => assert_eq!(code, 0),
        other => panic!("expected exit, got {other:?}"),
    }
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert_eq!(fake.resizes.lock().unwrap().as_slice(), &[(40, 100)]);
    assert_eq!(fake.shell_input.lock().unwrap().as_slice(), b"ls\r");

    // Sync push (multi-chunk) then install
    let dir = std::env::temp_dir().join("adb-manager-test");
    std::fs::create_dir_all(&dir).unwrap();
    let apk = dir.join("sample.apk");
    let content: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&apk, &content).unwrap();
    let mut progress_calls = 0;
    protocol::push_file(
        "FAKE123",
        &apk,
        "/data/local/tmp/test.apk",
        0o644,
        |_, _| progress_calls += 1,
    )
    .await
    .unwrap();
    assert!(progress_calls >= 2);
    {
        let pushed = fake.pushed.lock().unwrap();
        assert_eq!(pushed.len(), 1);
        assert_eq!(pushed[0].remote, "/data/local/tmp/test.apk");
        assert_eq!(pushed[0].mode, "420");
        assert_eq!(pushed[0].data, content);
    }
    let out = protocol::run_command("FAKE123", "pm install -r \"/data/local/tmp/test.apk\"")
        .await
        .unwrap();
    assert!(out.stdout.contains("Success"));
    let _ = std::fs::remove_dir_all(&dir);
}
