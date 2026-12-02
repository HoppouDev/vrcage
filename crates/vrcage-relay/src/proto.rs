//! Messages between the relay halves: length-prefixed JSON over a unix socket.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use vrchat_osc::models::OscNode;

/// Largest message accepted (an avatar's OSCQuery tree is far smaller).
const MAX_LEN: u32 = 4 << 20;

#[derive(Debug, Serialize, Deserialize)]
pub enum Msg {
    /// A service on the sender's side, with its OSCQuery tree. Sent again when the tree changes.
    ServiceUp { name: String, tree: OscNode },
    /// An OSC packet for the named service on the receiver's side.
    Osc { name: String, packet: Vec<u8> },
    /// A packet for an app without OSCQuery (host to VRChat's input, VRChat's output to the host).
    PlainOsc { packet: Vec<u8> },
}

pub async fn send(w: &mut (impl AsyncWrite + Unpin), msg: &Msg) -> Result<()> {
    let body = serde_json::to_vec(msg)?;
    w.write_u32(body.len() as u32).await?;
    w.write_all(&body).await?;
    Ok(())
}

/// `None` once the other half has closed the connection.
pub async fn recv(r: &mut (impl AsyncRead + Unpin)) -> Result<Option<Msg>> {
    let len = match r.read_u32().await {
        Ok(len) => len,
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if len > MAX_LEN {
        bail!("relay message of {len} bytes refused");
    }
    let mut body = vec![0; len as usize];
    r.read_exact(&mut body).await?;
    Ok(Some(serde_json::from_slice(&body)?))
}

#[tokio::test]
async fn round_trip_and_eof() {
    let (mut a, mut b) = tokio::io::duplex(1 << 16);
    let tree = OscNode {
        full_path: "/".into(),
        ..Default::default()
    };
    send(
        &mut a,
        &Msg::ServiceUp {
            name: "VRChat-Client-1".into(),
            tree,
        },
    )
    .await
    .unwrap();
    send(
        &mut a,
        &Msg::PlainOsc {
            packet: vec![1, 2, 3],
        },
    )
    .await
    .unwrap();
    drop(a);
    assert!(
        matches!(recv(&mut b).await.unwrap(), Some(Msg::ServiceUp { name, .. }) if name == "VRChat-Client-1")
    );
    assert!(
        matches!(recv(&mut b).await.unwrap(), Some(Msg::PlainOsc { packet }) if packet == [1, 2, 3])
    );
    assert!(recv(&mut b).await.unwrap().is_none());
}
