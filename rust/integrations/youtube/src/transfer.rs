use crate::{CHUNK_UNIT, Client, Code, Error, MAX_CHUNK, MAX_CHUNKS, Progress, Session, Transport};
use std::future::Future;

/// A host binds these operations to one immutable source version and one
/// fenced attempt. Recheck cancellation, authority and channel on authorize.
/// A failed save must stop this turn before another range is read.
pub trait Source: Send {
    type Error: Send;
    fn authorize(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send;
    fn read(
        &mut self,
        offset: u64,
        length: usize,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send;
    fn checkpoint(
        &mut self,
        progress: &Progress,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

#[derive(Clone, Copy, Debug)]
pub struct Budget {
    chunk_bytes: usize,
    max_chunks: usize,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            chunk_bytes: MAX_CHUNK,
            max_chunks: MAX_CHUNKS,
        }
    }
}
impl Budget {
    pub fn new(chunk_bytes: usize, max_chunks: usize) -> Result<Self, Error> {
        if !(CHUNK_UNIT..=MAX_CHUNK).contains(&chunk_bytes)
            || !chunk_bytes.is_multiple_of(CHUNK_UNIT)
            || !(1..=MAX_CHUNKS).contains(&max_chunks)
        {
            return Err(Code::InvalidInput.into());
        }
        Ok(Self {
            chunk_bytes,
            max_chunks,
        })
    }
}

pub enum TransferError<E> {
    Host(E),
    Provider(Error),
}
impl<E> std::fmt::Debug for TransferError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Host(_) => f.write_str("Host([redacted])"),
            Self::Provider(error) => error.fmt(f),
        }
    }
}

impl<T: Transport> Client<T> {
    /// Query on every invocation, including after a lost response. Return
    /// without a video ID when another bounded turn or a status probe is due.
    pub async fn transfer<S: Source>(
        &self,
        token: &str,
        session: &Session,
        size: u64,
        source: &mut S,
        budget: Budget,
    ) -> Result<Progress, TransferError<S::Error>> {
        use TransferError::{Host, Provider};
        crate::check_size(size).map_err(Provider)?;
        source.authorize().await.map_err(Host)?;
        let mut progress = self.query(token, session, size).await.map_err(Provider)?;
        source.checkpoint(&progress).await.map_err(Host)?;
        for _ in 0..budget.max_chunks {
            if progress.video_id.is_some() || progress.offset == size {
                break;
            }
            let offset = progress.offset;
            let length = (size - offset).min(budget.chunk_bytes as u64) as usize;
            source.authorize().await.map_err(Host)?;
            let bytes = source.read(offset, length).await.map_err(Host)?;
            if bytes.len() != length {
                return Err(Provider(Code::InvalidInput.into()));
            }
            source.authorize().await.map_err(Host)?;
            let next = self
                .upload_chunk(token, session, size, offset, bytes)
                .await
                .map_err(Provider)?;
            if next.offset < offset
                || (next.video_id.is_none() && next.offset > offset + length as u64)
            {
                return Err(Provider(Code::InvalidResponse.into()));
            }
            if next.video_id.is_none() && next.offset == offset {
                return Err(Provider(Code::Transient.into()));
            }
            source.checkpoint(&next).await.map_err(Host)?;
            progress = next;
        }
        Ok(progress)
    }
}
