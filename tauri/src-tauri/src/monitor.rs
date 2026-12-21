use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use sysinfo::{Disks, Process, ProcessesToUpdate, System, Uid, Users};

use crate::gpu::GpuSample;
use crate::model::{DiskInfo, ProcessInfo, Snapshot, SystemInfo};
use crate::platform;

/// Owns the long-lived `sysinfo` samplers. CPU percentages are deltas between two
/// refreshes, so the `System` must never be recreated.
pub struct Monitor {
    system: System,
    disks: Disks,
    users: Users,
    uid_names: HashMap<Uid, String>,
    samples: u32,
    previous_pids: HashSet<u32>,
    software_names: platform::SoftwareNames,
}

impl Monitor {
    pub fn new() -> Self {
        let system = System::new_all();
        let disks = Disks::new_with_refreshed_list();
        let users = Users::new_with_refreshed_list();
        let uid_names = build_uid_names(&users);

        Monitor {
            system,
            disks,
            users,
            uid_names,
            samples: 0,
            previous_pids: HashSet::new(),
            software_names: platform::software_name_index(),
        }
    }

    /// Two refreshes spaced beyond `MINIMUM_CPU_UPDATE_INTERVAL` so the first
    /// snapshot already carries meaningful CPU usage.
    pub fn prewarm(&mut self) {
        self.system.refresh_cpu_usage();
        std::thread::sleep(std::time::Duration::from_millis(250));
        self.system
            .refresh_processes(ProcessesToUpdate::All, true);
        self.system.refresh_cpu_usage();
        // The prewarm already produced real CPU deltas for these processes, so
        // the very first snapshot returned to the UI can mark them as valid.
        self.previous_pids = self
            .system
            .processes()
            .keys()
            .map(|pid| pid.as_u32())
            .collect();
    }

    pub fn kill(&mut self, pid: u32) -> Result<(), String> {
        let target = sysinfo::Pid::from_u32(pid);
        let killed = self
            .system
            .process(target)
            .map(|process| process.kill())
            .unwrap_or(false);

        if killed {
            Ok(())
        } else {
            Err(format!("could not terminate process {pid}"))
        }
    }

    pub fn snapshot(&mut self, gpu: &GpuSample) -> Snapshot {
        self.system
            .refresh_processes(ProcessesToUpdate::All, true);
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.disks.refresh(false);

        self.samples += 1;
        if self.samples % 30 == 0 {
            self.users.refresh();
            self.uid_names = build_uid_names(&self.users);
        }
        if self.samples % 120 == 0 {
            self.software_names.refresh();
        }

        let windows = platform::scan_windows();
        let mut pids = HashSet::with_capacity(self.system.processes().len());
        let mut processes = Vec::with_capacity(self.system.processes().len());

        for process in self.system.processes().values() {
            let pid = process.pid().as_u32();
            pids.insert(pid);

            let full_path = process
                .exe()
                .map(display_path)
                .filter(|path| !path.is_empty())
                .unwrap_or_default();

            // Kernel threads have neither an executable nor a command line and are
            // not interesting in a user-facing process list.
            if cfg!(target_os = "linux") && full_path.is_empty() && process.cmd().is_empty() {
                continue;
            }

            let name = process_name(process, &full_path, pid);
            let wm_class = windows.wm_classes.get(&pid).map(String::as_str);
            let software_name = self.software_names.resolve(&full_path, &name, wm_class);
            let cpu_usage = process.cpu_usage();
            let not_responding = windows.hung_pids.contains(&pid);
            let (status, status_kind) = status_of(process, not_responding);

            processes.push(ProcessInfo {
                pid,
                software_name,
                name,
                username: username_of(process, &self.uid_names),
                full_path,
                status,
                status_kind,
                cpu_valid: self.previous_pids.contains(&pid),
                cpu_usage,
                memory_bytes: process.memory(),
                is_admin: platform::is_admin(process),
                has_window: windows.visible_pids.contains(&pid),
                not_responding,
            });
        }

        processes.sort_by_key(|process| process.pid);
        self.previous_pids = pids;

        Snapshot {
            system: self.system_info(gpu),
            processes,
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|value| value.as_millis() as u64)
                .unwrap_or_default(),
        }
    }

    fn system_info(&self, gpu: &GpuSample) -> SystemInfo {
        let cpu_name = cpu_name(&self.system);
        let memory_total = self.system.total_memory();
        let memory_used = self.system.used_memory();
        let memory_usage = if memory_total > 0 {
            memory_used as f64 as f32 / memory_total as f64 as f32 * 100.0
        } else {
            0.0
        };

        SystemInfo {
            cpu_usage: self.system.global_cpu_usage().clamp(0.0, 100.0),
            cpu_name,
            memory_total,
            memory_used,
            memory_usage: memory_usage.clamp(0.0, 100.0),
            disks: self.disks.list().iter().map(disk_info).collect(),
            gpu_name: gpu.name.clone(),
            gpu_usage: gpu.usage,
            gpu_available: gpu.available,
            gpu_memory: gpu.memory_bytes,
        }
    }
}

fn build_uid_names(users: &Users) -> HashMap<Uid, String> {
    users
        .list()
        .iter()
        .map(|user| (user.id().clone(), user.name().to_string()))
        .collect()
}

/// `-1` is sysinfo's sentinel for "no process information"; ignore it.
fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy().to_string();
    text.strip_suffix(" (deleted)")
        .or_else(|| text.strip_suffix("(deleted)"))
        .map(str::to_string)
        .unwrap_or(text)
}

fn process_name(process: &Process, full_path: &str, pid: u32) -> String {
    if let Some(file_name) = Path::new(full_path).file_name() {
        return file_name.to_string_lossy().to_string();
    }

    let name = process.name().to_string_lossy().to_string();
    let name = name
        .strip_suffix(" (deleted)")
        .unwrap_or(&name)
        .trim()
        .to_string();

    if name.is_empty() {
        format!("pid {pid}")
    } else {
        name
    }
}

fn username_of(process: &Process, uid_names: &HashMap<Uid, String>) -> String {
    let Some(uid) = process.user_id().or(process.effective_user_id()) else {
        return String::new();
    };
    if let Some(name) = uid_names.get(uid) {
        return name.clone();
    }
    // Linux: decimal UID. Windows: the SID string (sysinfo's `Sid` implements
    // `Display`), never a number.
    format!("{}", &**uid)
}

fn status_of(process: &Process, not_responding: bool) -> (String, String) {
    if not_responding {
        return ("Not Responding".to_string(), "notresponding".to_string());
    }

    use sysinfo::ProcessStatus as State;
    let (text, kind) = match process.status() {
        State::Run => ("Running", "running"),
        State::Sleep => ("Sleeping", "sleeping"),
        State::UninterruptibleDiskSleep => ("Disk Wait", "disk"),
        State::Zombie => ("Zombie", "zombie"),
        State::Stop | State::Tracing | State::Suspended => ("Stopped", "stopped"),
        State::Idle | State::Parked => ("Idle", "idle"),
        _ => ("Running", "running"),
    };

    (text.to_string(), kind.to_string())
}

fn cpu_name(system: &System) -> String {
    let brand = system
        .cpus()
        .first()
        .map(|cpu| cpu.brand().trim().to_string())
        .unwrap_or_default();

    if !brand.is_empty() {
        return brand;
    }

    let cores = system.cpus().len().max(1);
    format!("{cores} cores")
}

fn disk_info(disk: &sysinfo::Disk) -> DiskInfo {
    let mount_point = disk.mount_point().to_string_lossy().to_string();
    let total = disk.total_space();
    let free = disk.available_space();
    let name = if cfg!(windows) {
        mount_point.trim_end_matches(['\\', '/']).to_string()
    } else {
        mount_point.clone()
    };

    DiskInfo {
        name,
        usage_percentage: if total > 0 {
            ((total - free.min(total)) as f64 / total as f64 * 100.0) as f32
        } else {
            0.0
        },
        mount_point,
        total_bytes: total,
        free_bytes: free,
    }
}
