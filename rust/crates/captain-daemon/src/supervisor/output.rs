//! The queue between a run's output readers and its pump (#501). Bounded, so a program that
//! prints faster than the headless screen parses is held back by the pty, as a real terminal holds
//! it back, instead of queueing output in memory and leaving the screen seconds behind.

use tokio::sync::mpsc;

/// Chunks in flight per run: with 64 KiB reads, at most 512 KiB behind the pty.
pub const QUEUE_CHUNKS: usize = 8;

/// One pump turn parses at most this much, so a flooding run still yields to the others.
pub const MAX_BATCH: usize = 1024 * 1024;

pub type OutTx = mpsc::Sender<Vec<u8>>;
pub type OutRx = mpsc::Receiver<Vec<u8>>;

#[must_use]
pub fn queue() -> (OutTx, OutRx) {
    mpsc::channel(QUEUE_CHUNKS)
}

/// `first` plus whatever is already queued behind it, up to [`MAX_BATCH`]: one log write, one
/// screen lock and one hook call per batch instead of per read.
pub fn batch(first: Vec<u8>, rx: &mut OutRx) -> Vec<u8> {
    let mut bytes = first;
    while bytes.len() < MAX_BATCH {
        match rx.try_recv() {
            Ok(more) => bytes.extend_from_slice(&more),
            Err(_) => break,
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn batch_joins_queued_chunks_up_to_the_cap() {
        let (tx, mut rx) = queue();
        tx.send(b"b".to_vec()).await.unwrap();
        tx.send(b"c".to_vec()).await.unwrap();
        assert_eq!(batch(b"a".to_vec(), &mut rx), b"abc");
        assert_eq!(batch(b"d".to_vec(), &mut rx), b"d", "nothing queued");

        tx.send(vec![1; 10]).await.unwrap();
        let big = batch(vec![0; MAX_BATCH], &mut rx);
        assert_eq!(big.len(), MAX_BATCH, "a full batch leaves the rest queued");
        assert_eq!(rx.try_recv().unwrap(), vec![1; 10]);
    }

    #[tokio::test]
    async fn the_queue_is_bounded() {
        let (tx, _rx) = queue();
        for _ in 0..QUEUE_CHUNKS {
            tx.try_send(Vec::new()).unwrap();
        }
        assert!(
            tx.try_send(Vec::new()).is_err(),
            "a full queue holds the reader back"
        );
    }
}
