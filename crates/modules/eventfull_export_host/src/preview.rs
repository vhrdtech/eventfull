//! The first rows of an export, in memory.

use std::collections::VecDeque;
use std::io::{Cursor, Error, ErrorKind, Seek, SeekFrom, Write};

use eventfull_export_api::{DataOwned, LossOwned, ShapeOwned, TrackOwned};

use crate::{ExportError, Exporter, Order, Output, Pace, Source, SourceError, held, split_off};

/// The most bytes of each file of a preview.
pub const PREVIEW_BYTES_MAX: usize = 4 << 20;

impl Exporter<'_> {
    /// The person's file as it would be with only the first `rows_max` rows, frames, changes or steps of `sources`, tracks in
    /// their order. It reads them from the sources, so give it sources of its own.
    ///
    /// # Errors
    ///
    /// As [export](Self::export), and an [ExportError::Write] beyond [PREVIEW_BYTES_MAX].
    pub async fn preview(
        &self,
        order: &Order,
        sources: &mut [Box<dyn Source + '_>],
        rows_max: usize,
        pace: Pace<'_>,
    ) -> Result<Vec<u8>, ExportError> {
        let mut room = rows_max;
        let mut first: Vec<Box<dyn Source>> = Vec::with_capacity(sources.len());
        for source in sources {
            first.push(Box::new(First::of(source.as_mut(), &mut room).map_err(ExportError::Source)?));
        }
        let verdict = self.check(order, &first).await?;
        let mut files: Vec<Bounded> = verdict.files.iter().map(|_| Bounded::default()).collect();
        let outputs = files.iter_mut().map(|file| -> Box<dyn Output + '_> { Box::new(file) }).collect();
        self.export_to(order, &mut first, outputs, pace).await?;
        Ok(files.into_iter().next().unwrap_or_default().0.into_inner())
    }
}

/// The first blocks of a source.
struct First {
    track: TrackOwned,
    blocks: VecDeque<DataOwned>,
    losses: Vec<LossOwned>,
}

impl First {
    /// As much of `source` as there is `room` for, which it takes. Its track says how much that is.
    fn of(source: &mut dyn Source, room: &mut usize) -> Result<Self, SourceError> {
        let (mut track, losses) = (source.track().clone(), source.losses());
        let (mut blocks, mut length, mut gaps) = (VecDeque::new(), 0_u64, 0_u64);
        while *room > 0 {
            let Some(mut data) = source.next()? else { break };
            if held(&track.shape, &data) > *room {
                drop(split_off(&track.shape, &mut data, *room));
            }
            let rows = held(&track.shape, &data);
            *room -= rows;
            if let DataOwned::Samples { missing, .. } = &data {
                gaps = gaps.saturating_add(*missing);
            }
            length = length.saturating_add(rows as u64);
            blocks.push_back(data);
        }
        let all = Some(length.saturating_add(gaps));
        match &mut track.shape {
            ShapeOwned::Table { rows, .. } => *rows = all,
            ShapeOwned::Samples { frames, missing, .. } => (*frames, *missing) = (all, Some(gaps)),
            ShapeOwned::CanFrames { frames, .. } => *frames = all,
            ShapeOwned::Levels { changes, .. } => *changes = all,
            ShapeOwned::Grid { steps, .. } => *steps = all,
            // recorded blocks have no preview: their files are not for reading
            ShapeOwned::SampleBlocks { .. } | ShapeOwned::SignalBlocks { .. } | ShapeOwned::Unknown(_) => {}
        }
        Ok(Self { track, blocks, losses })
    }
}

impl Source for First {
    fn track(&self) -> &TrackOwned {
        &self.track
    }

    fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
        Ok(self.blocks.pop_front())
    }

    fn losses(&self) -> Vec<LossOwned> {
        self.losses.clone()
    }
}

/// A buffer of at most [PREVIEW_BYTES_MAX].
#[derive(Default)]
struct Bounded(Cursor<Vec<u8>>);

impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let end = self.0.position().saturating_add(bytes.len() as u64);
        if end > PREVIEW_BYTES_MAX as u64 {
            return Err(Error::new(
                ErrorKind::FileTooLarge,
                format!("a preview holds at most {} MiB", PREVIEW_BYTES_MAX >> 20),
            ));
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Bounded {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}
