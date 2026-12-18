//! The files of the ride being recorded: a GPX log, and a FIT file with the
//! same name. Points are collected in memory and written now and then;
//! after every write both files on the card are complete.

use alloc::string::String;
use alloc::vec::Vec;

use embedded_sdmmc::BlockDevice;
use ferrovelo_core::fit::{Activity, HEADER_LEN};
use ferrovelo_core::record::{RideStats, Sample, gpx};
use ferrovelo_core::sensors::Readings;
use log::{info, warn};

use crate::storage::{self, Error, MapStore, RideLog};

/// Unwritten data beyond this is dropped when the card cannot be written.
const MAX_PENDING: usize = 64 * 1024;

pub struct RideFiles {
    gpx: RideLog,
    gpx_pending: String,
    /// `None` if the FIT file could not be created: the GPX carries on.
    fit: Option<RideLog>,
    fit_pending: Vec<u8>,
    activity: Activity,
}

impl RideFiles {
    /// Creates the files for a ride starting with `first`.
    pub fn create<D: BlockDevice>(store: &MapStore<D>, first: &Sample) -> Option<Self>
    where
        D::Error: core::error::Error,
    {
        let mut header = String::new();
        gpx::header(&mut header, &first.time).ok()?;
        let gpx = store
            .create_ride(&first.time, header.as_bytes())
            .inspect_err(|e| warn!("cannot create a ride log: {e:?}"))
            .ok()?;
        info!("recording the ride to {}/{}", storage::RIDE_DIR, gpx.name);
        // The FIT header is written with the first flush, once it can count.
        let fit = store
            .create_companion(&gpx, "FIT", &[0; HEADER_LEN])
            .inspect_err(|e| warn!("cannot create the FIT file: {e:?}"))
            .ok();
        let mut activity = Activity::new();
        let mut fit_pending = Vec::new();
        activity.begin(&mut |b| fit_pending.extend_from_slice(b), first);
        Some(Self {
            gpx,
            gpx_pending: String::new(),
            fit,
            fit_pending,
            activity,
        })
    }

    /// Adds a track point; `stats` are the ride's totals including it.
    pub fn point(&mut self, sample: &Sample, stats: &RideStats, sensors: &Readings) {
        let _ = gpx::point(&mut self.gpx_pending, sample, sensors);
        let pending = &mut self.fit_pending;
        self.activity.record(
            &mut |b| pending.extend_from_slice(b),
            sample,
            stats.distance_m,
            sensors,
        );
    }

    /// Bytes collected but not written yet.
    pub fn pending(&self) -> usize {
        self.gpx_pending.len()
    }

    /// Writes what was collected; `stats` go into the FIT summary.
    pub fn flush<D: BlockDevice>(&mut self, store: &MapStore<D>, stats: &RideStats)
    where
        D::Error: core::error::Error,
    {
        if self.gpx_pending.is_empty() {
            return;
        }
        let t = esp_hal::time::Instant::now();
        let gpx_bytes = self.gpx_pending.len();
        match store.append_ride(
            &mut self.gpx,
            self.gpx_pending.as_bytes(),
            gpx::FOOTER.as_bytes(),
        ) {
            Ok(()) => self.gpx_pending.clear(),
            Err(e) => {
                warn!("writing the GPX log: {e:?}");
                if self.gpx_pending.len() > MAX_PENDING {
                    warn!("dropping {} bytes of GPX log", self.gpx_pending.len());
                    self.gpx_pending.clear();
                }
            }
        }
        let fit_bytes = self.fit_pending.len();
        if let Some(fit) = self.fit.as_mut() {
            let mut trailer = Vec::new();
            let head = self
                .activity
                .finish(stats, &mut |b| trailer.extend_from_slice(b));
            match store.append_ride_with_head(fit, &head, &self.fit_pending, &trailer) {
                Ok(()) => self.fit_pending.clear(),
                Err(e) => warn!("writing the FIT file: {e:?}"),
            }
        }
        if self.fit_pending.len() > MAX_PENDING {
            // The FIT body cannot skip bytes: give up on the file.
            warn!("dropping the FIT file");
            self.fit = None;
            self.fit_pending = Vec::new();
        }
        info!(
            "ride log: {gpx_bytes} + {fit_bytes} bytes in {} ms",
            t.elapsed().as_millis()
        );
    }

    /// The files as they are on the card: GPX, and FIT if there is one.
    #[allow(clippy::type_complexity)]
    pub fn read_back<D: BlockDevice>(
        &self,
        store: &MapStore<D>,
    ) -> Result<(Vec<u8>, Option<Vec<u8>>), Error<D::Error>>
    where
        D::Error: core::error::Error,
    {
        let gpx = store.read_ride(&self.gpx)?;
        let fit = self.fit.as_ref().map(|f| store.read_ride(f)).transpose()?;
        Ok((gpx, fit))
    }
}
