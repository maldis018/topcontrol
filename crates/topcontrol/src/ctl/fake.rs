//! In-memory OS audio and volume keys for the controller's tests.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use anyhow::Result;

use super::{Key, NeedsPermission, NoVolume, OsAudio, OsVolume, Press, VolumeKeys};

#[derive(Default)]
pub struct World {
    pub default_is_e50: bool,
    pub e50: Option<OsVolume>,
    pub no_volume: bool,
    pub set_norm_calls: u32,
    pub set_db_calls: Vec<f64>,
}

pub struct FakeAudio(pub Arc<Mutex<World>>);

impl OsAudio for FakeAudio {
    fn default_output(&mut self) -> Result<(String, bool)> {
        Ok(("fake".into(), self.0.lock().unwrap().default_is_e50))
    }

    fn e50(&mut self) -> Result<Option<OsVolume>> {
        let w = self.0.lock().unwrap();
        if w.no_volume && w.e50.is_some() {
            return Err(NoVolume.into());
        }
        Ok(w.e50.clone())
    }

    fn set_norm(&mut self, v: &OsVolume) -> Result<OsVolume> {
        let mut w = self.0.lock().unwrap();
        w.set_norm_calls += 1;
        let n = OsVolume {
            percent: 100.0,
            max_db: 0.0,
            at_norm: true,
            ..v.clone()
        };
        w.e50 = Some(n.clone());
        Ok(n)
    }

    fn set_db(&mut self, v: &OsVolume, max_db: f64) -> Result<OsVolume> {
        let mut w = self.0.lock().unwrap();
        w.set_db_calls.push(max_db);
        let n = OsVolume {
            percent: 10f64.powf(max_db / 20.0) * 100.0,
            max_db,
            at_norm: max_db.abs() < 1e-9,
            ..v.clone()
        };
        w.e50 = Some(n.clone());
        Ok(n)
    }
}

#[derive(Default)]
pub struct FakeKeys {
    pub taken: bool,
    /// Shared so a test can grant the permission while the controller
    /// holds the keys.
    pub permission_missing: Arc<Mutex<bool>>,
}

impl VolumeKeys for FakeKeys {
    fn take_over(&mut self) -> Result<()> {
        if *self.permission_missing.lock().unwrap() {
            return Err(NeedsPermission("grant it".into()).into());
        }
        self.taken = true;
        Ok(())
    }
    fn release(&mut self) -> Result<()> {
        self.taken = false;
        Ok(())
    }
    fn is_taken(&self) -> bool {
        self.taken
    }
    fn listen(&mut self, _: Sender<(Key, Press)>) -> Result<()> {
        Ok(())
    }
    fn describe(&self) -> String {
        format!("taken={}", self.taken)
    }
    fn desktop(&self) -> &'static str {
        "Desktop"
    }
}
