#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc;

fn main() {
  tauri::Builder::default()
    .plugin(tauri_plugin_dialog::init())
    .invoke_handler(tauri::generate_handler![
      ipc::ping,
      ipc::version,
      ipc::admission_status,
      ipc::kernel_solve,
      ipc::kernel_dispatch,
      ipc::native_file_dialog,
      ipc::write_project_file,
      ipc::read_project_file,
      ipc::compile_arduino_sketch,
    ])
    .run(tauri::generate_context!())
    .expect("error while running Electrophysics Lab desktop shell");
}
