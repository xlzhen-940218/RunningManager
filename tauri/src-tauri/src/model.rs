use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub system: SystemInfo,
    pub processes: Vec<ProcessInfo>,
    pub timestamp: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    pub cpu_usage: f32,
    pub cpu_name: String,
    pub memory_total: u64,
    pub memory_used: u64,
    pub memory_usage: f32,
    pub disks: Vec<DiskInfo>,
    pub gpu_name: String,
    pub gpu_usage: f32,
    pub gpu_available: bool,
    pub gpu_memory: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub name: String,
    pub mount_point: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub usage_percentage: f32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessInfo {
    pub pid: u32,
    /// Friendly software/application name shown in the NAME column.
    pub software_name: String,
    /// Executable file name shown in the EXECUTE column.
    pub name: String,
    pub username: String,
    pub full_path: String,
    pub status: String,
    pub status_kind: String,
    pub cpu_usage: f32,
    pub cpu_valid: bool,
    pub memory_bytes: u64,
    pub is_admin: bool,
    pub has_window: bool,
    pub not_responding: bool,
}
