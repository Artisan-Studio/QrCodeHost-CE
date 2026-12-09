//! End-to-end against a tiny in-process SMTP server (plain, tls=none).

use qr_core::mail::{Email, Mailer};
use qr_core::Error;
use qr_mail_smtp::{SmtpConfig, SmtpMailer, Tls};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// Accepts one connection, speaks just enough SMTP, returns the commands and
/// the DATA payload it saw. `reject_rcpt` makes RCPT answer 550.
async fn serve_one(l: TcpListener, reject_rcpt: bool) -> (Vec<String>, String) {
    let (s, _) = l.accept().await.unwrap();
    let (r, mut w) = s.into_split();
    let mut r = BufReader::new(r);
    let mut cmds = Vec::new();
    let mut data = String::new();
    w.write_all(b"220 fake ESMTP\r\n").await.unwrap();
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line).await.unwrap() == 0 {
            break;
        }
        let cmd = line.trim_end().to_owned();
        let up = cmd.to_ascii_uppercase();
        cmds.push(cmd);
        if up.starts_with("EHLO") {
            w.write_all(b"250-fake\r\n250 8BITMIME\r\n").await.unwrap();
        } else if up.starts_with("RCPT TO") {
            let reply: &[u8] = if reject_rcpt {
                b"550 no such user\r\n"
            } else {
                b"250 ok\r\n"
            };
            w.write_all(reply).await.unwrap();
        } else if up == "DATA" {
            w.write_all(b"354 go\r\n").await.unwrap();
            loop {
                line.clear();
                r.read_line(&mut line).await.unwrap();
                if line == ".\r\n" {
                    break;
                }
                data.push_str(&line);
            }
            w.write_all(b"250 queued\r\n").await.unwrap();
        } else if up == "QUIT" {
            w.write_all(b"221 bye\r\n").await.unwrap();
            break;
        } else {
            w.write_all(b"250 ok\r\n").await.unwrap();
        }
    }
    (cmds, data)
}

fn mailer(port: u16) -> SmtpMailer {
    SmtpMailer::new(&SmtpConfig {
        host: "127.0.0.1".into(),
        port,
        username: None,
        password: None,
        tls: Tls::None,
        from: "QR Crate <noreply@example.com>".into(),
    })
    .unwrap()
}

fn email() -> Email {
    Email {
        to: "dest@example.org".into(),
        subject: "Verify your address".into(),
        text: "click the link".into(),
        html: Some("<a href=\"https://x\">link</a>".into()),
    }
}

#[tokio::test]
async fn delivers_message() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let srv = tokio::spawn(serve_one(l, false));
    mailer(port).send(&email()).await.unwrap();
    let (cmds, data) = srv.await.unwrap();
    assert!(
        cmds.iter().any(|c| c == "MAIL FROM:<noreply@example.com>"),
        "{cmds:?}"
    );
    assert!(
        cmds.iter().any(|c| c == "RCPT TO:<dest@example.org>"),
        "{cmds:?}"
    );
    assert!(data.contains("Subject: Verify your address"), "{data}");
    assert!(data.contains("multipart/alternative"), "{data}");
    assert!(data.contains("click the link"), "{data}");
}

#[tokio::test]
async fn server_rejection_maps_to_storage_error() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let srv = tokio::spawn(serve_one(l, true));
    let err = mailer(port).send(&email()).await.unwrap_err();
    assert!(matches!(err, Error::Storage(_)), "{err:?}");
    let _ = srv.await;
}

#[tokio::test]
async fn unreachable_server_maps_to_storage_error() {
    // Bind then drop to get a port nobody listens on.
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let err = mailer(port).send(&email()).await.unwrap_err();
    assert!(matches!(err, Error::Storage(_)), "{err:?}");
}
