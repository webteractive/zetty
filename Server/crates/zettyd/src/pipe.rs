//! Byte pipes: a joined or dialled connection carries another peer's
//! protocol unchanged.

use tokio::io::{AsyncRead, AsyncWrite, copy_bidirectional};

/// Copies both ways until both directions are done: one side's end of
/// input is passed on as the other's, so each closes in turn, and both are
/// dropped when this returns.
pub async fn splice<A, B>(mut a: A, mut b: B)
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    let _ = copy_bidirectional(&mut a, &mut b).await;
}
