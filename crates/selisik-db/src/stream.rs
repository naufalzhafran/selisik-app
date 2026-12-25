use crate::{Field, Result, Row};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::{CancellationToken, DropGuard};

/// Rows of a query, read in chunks. Dropping it stops the query.
#[derive(Debug)]
pub struct RowStream {
    pub fields: Vec<Field>,
    /// How many rows there will be, if known.
    pub total_rows: Option<u64>,
    chunks: mpsc::Receiver<Result<Vec<Row>>>,
    _stop: DropGuard,
}

impl RowStream {
    /// The next rows, or `None` at the end.
    pub async fn next(&mut self) -> Option<Result<Vec<Row>>> {
        self.chunks.recv().await
    }
}

/// The side of a stream that reads from the database.
pub(crate) struct Producer {
    fields: Option<oneshot::Sender<Result<Vec<Field>>>>,
    chunks: mpsc::Sender<Result<Vec<Row>>>,
    rows: Vec<Row>,
    size: usize,
    pub stop: CancellationToken,
}

pub(crate) struct Pending {
    fields: oneshot::Receiver<Result<Vec<Field>>>,
    chunks: mpsc::Receiver<Result<Vec<Row>>>,
    stop: CancellationToken,
}

pub(crate) fn channel(size: usize) -> (Producer, Pending) {
    let (fields, fields_receiver) = oneshot::channel();
    let (chunks, chunks_receiver) = mpsc::channel(1);
    let stop = CancellationToken::new();
    let producer = Producer {
        fields: Some(fields),
        chunks,
        rows: Vec::new(),
        size: size.max(1),
        stop: stop.clone(),
    };
    let pending = Pending {
        fields: fields_receiver,
        chunks: chunks_receiver,
        stop,
    };
    (producer, pending)
}

impl Pending {
    /// Waits until the query has started to return rows.
    pub async fn open(self) -> Result<RowStream> {
        let guard = self.stop.drop_guard();
        // Nothing is sent if the statement returns no rows.
        let fields = self.fields.await.unwrap_or_else(|_| Ok(Vec::new()))?;
        Ok(RowStream {
            fields,
            total_rows: None,
            chunks: self.chunks,
            _stop: guard,
        })
    }
}

impl Producer {
    pub fn fields(&mut self, fields: Vec<Field>) {
        if let Some(sender) = self.fields.take() {
            let _ = sender.send(Ok(fields));
        }
    }

    /// Adds a row. The chunk it returns, if any, has to be sent.
    fn push(&mut self, row: Row) -> Option<Vec<Row>> {
        self.rows.push(row);
        (self.rows.len() >= self.size).then(|| std::mem::take(&mut self.rows))
    }

    /// Sends a row. Returns `false` if nobody reads the stream any more.
    pub async fn row(&mut self, row: Row) -> bool {
        match self.push(row) {
            Some(chunk) => self.chunks.send(Ok(chunk)).await.is_ok(),
            None => !self.stop.is_cancelled(),
        }
    }

    /// Like `row`, for a thread that may block.
    pub fn blocking_row(&mut self, row: Row) -> bool {
        match self.push(row) {
            Some(chunk) => self.chunks.blocking_send(Ok(chunk)).is_ok(),
            None => !self.stop.is_cancelled(),
        }
    }

    fn last(&mut self, result: Result<()>) -> Vec<Result<Vec<Row>>> {
        let mut last = Vec::new();
        if !self.rows.is_empty() {
            last.push(Ok(std::mem::take(&mut self.rows)));
        }
        if let Err(error) = result {
            match self.fields.take() {
                Some(sender) => drop(sender.send(Err(error))),
                None => last.push(Err(error)),
            }
        }
        last
    }

    pub async fn finish(mut self, result: Result<()>) {
        for chunk in self.last(result) {
            let _ = self.chunks.send(chunk).await;
        }
    }

    pub fn blocking_finish(mut self, result: Result<()>) {
        for chunk in self.last(result) {
            let _ = self.chunks.blocking_send(chunk);
        }
    }
}
