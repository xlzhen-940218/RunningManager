use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::gpu::{self, GpuSample};
use crate::monitor::Monitor;

pub struct AppState {
    pub monitor: Mutex<Monitor>,
    /// exe path -> data URL (`None` means "no icon available", cached so a
    /// failing path is not retried every refresh).
    pub icons: Mutex<HashMap<String, Option<String>>>,
    pub gpu: Arc<Mutex<GpuSample>>,
}

impl AppState {
    pub fn new() -> Self {
        let mut monitor = Monitor::new();
        monitor.prewarm();

        let gpu = Arc::new(Mutex::new(gpu::initial_sample()));
        gpu::spawn_sampler(gpu.clone());

        AppState {
            monitor: Mutex::new(monitor),
            icons: Mutex::new(HashMap::new()),
            gpu,
        }
    }
}
