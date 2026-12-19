// SPDX-FileCopyrightText: 2026 Nagy Péter Zalán (H4ck3r_pr0_g4m3r)
// SPDX-License-Identifier: LicenseRef-NPZ-SL-1.0

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod catalog;
mod github;
mod install;
mod registry;
mod version;
mod winapi;

use catalog::{App, AppView};
use github::{Net, Problem};
use install::{Outcome, Progress};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

struct AppState {
    apps: Mutex<Vec<App>>,
    data_dir: PathBuf,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    apps: Vec<AppView>,
    checked_at: Option<i64>,
    problem: Option<Problem>,
    /// Discovery failed and there's nothing cached to show.
    error: Option<String>,
}

async fn snapshot(state: &AppState, online: bool) -> Snapshot {
    let net = Net::load(&state.data_dir, online);
    let result = catalog::discover(&net).await;
    net.save(online);
    match result {
        Ok(d) => {
            let views = d.apps.iter().map(App::view).collect();
            *state.apps.lock().unwrap() = d.apps;
            Snapshot { apps: views, checked_at: net.checked_at(), problem: net.problem(), error: None }
        }
        Err(e) => Snapshot {
            apps: vec![],
            checked_at: net.checked_at(),
            problem: net.problem(),
            error: Some(e),
        },
    }
}

/// What's on disk from last time: instant, no network.
#[tauri::command]
async fn cached(state: State<'_, AppState>) -> Result<Snapshot, ()> {
    Ok(snapshot(&state, false).await)
}

/// Ask GitHub (with conditional requests, so it's cheap).
#[tauri::command]
async fn refresh(state: State<'_, AppState>) -> Result<Snapshot, ()> {
    Ok(snapshot(&state, true).await)
}

#[tauri::command]
fn is_running(state: State<'_, AppState>, repo: String) -> bool {
    let app = state.apps.lock().unwrap().iter().find(|a| a.repo == repo).cloned();
    app.is_some_and(|a| install::running(&a))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallResult {
    /// done | unchanged | cancelled | running | cantWrite | error | restarting
    result: &'static str,
    message: Option<String>,
    app: Option<AppView>,
}

#[tauri::command]
async fn install(handle: AppHandle, state: State<'_, AppState>, repo: String, close_first: bool) -> Result<InstallResult, ()> {
    let Some(app) = state.apps.lock().unwrap().iter().find(|a| a.repo == repo).cloned() else {
        return Ok(InstallResult { result: "error", message: Some("This app is no longer listed. Refresh and try again.".into()), app: None });
    };
    let emit = {
        let handle = handle.clone();
        let repo = repo.clone();
        move |stage: &'static str, received: u64, total: u64| {
            let _ = handle.emit("progress", Progress { repo: repo.clone(), stage, received, total });
        }
    };

    if app.is_self {
        return Ok(match install::self_update(&app, emit).await {
            Ok(new_exe) if !winapi::launch(&new_exe.to_string_lossy()) => {
                install::rollback_self();
                InstallResult { result: "error", message: Some("The new version wouldn't start, so Puhdater kept this one.".into()), app: None }
            }
            Ok(_) => {
                let h = handle.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    h.exit(0);
                });
                InstallResult { result: "restarting", message: None, app: None }
            }
            Err(e) if e == "CANT_WRITE" => InstallResult { result: "cantWrite", message: None, app: None },
            Err(e) => InstallResult { result: "error", message: Some(e), app: None },
        });
    }

    let downloads = state.data_dir.join("downloads");
    let outcome = install::install(&app, &downloads, close_first, emit).await;

    // Re-read the registry so the row reflects what's really installed now.
    let mut updated = app.clone();
    updated.refresh_installed(&registry::scan());
    if let Some(slot) = state.apps.lock().unwrap().iter_mut().find(|a| a.repo == repo) {
        *slot = updated.clone();
    }
    let view = Some(updated.view());
    Ok(match outcome {
        Ok(Outcome::Done) => InstallResult { result: "done", message: None, app: view },
        Ok(Outcome::Unchanged) => InstallResult { result: "unchanged", message: None, app: view },
        Ok(Outcome::Cancelled) => InstallResult { result: "cancelled", message: None, app: view },
        Err(e) if e == "RUNNING" => InstallResult { result: "running", message: None, app: view },
        Err(e) => InstallResult { result: "error", message: Some(e), app: view },
    })
}

/// Open a GitHub page in the default browser. Only github.com links.
#[tauri::command]
fn open_link(handle: AppHandle, url: String) {
    if url.starts_with("https://github.com/") {
        let _ = handle.opener().open_url(url, None::<&str>);
    }
}

fn main() {
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let data_dir = app.path().app_local_data_dir()?;
            app.manage(AppState { apps: Mutex::new(vec![]), data_dir });

            let init = format!("window.PUHDATER_VERSION = '{}';", env!("CARGO_PKG_VERSION"));
            let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Puhdater")
                .inner_size(500.0, 680.0)
                .min_inner_size(380.0, 440.0)
                .initialization_script(&init)
                .visible(false);
            let window = builder.build()?;
            // Only once this version has started properly is the previous one deleted.
            install::cleanup_old();
            // Safety net: if the page never asks to be shown, show it anyway.
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(2500));
                if !window.is_visible().unwrap_or(true) {
                    let _ = window.show();
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![cached, refresh, is_running, install, open_link, show])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        let msg = e.to_string();
        if msg.to_lowercase().contains("webview2") || msg.to_lowercase().contains("webview") {
            winapi::error_box(
                "Puhdater",
                "Puhdater needs Microsoft Edge WebView2, which isn't installed on this PC.\n\nGet it from https://go.microsoft.com/fwlink/p/?LinkId=2124703 and then open Puhdater again.",
            );
        } else {
            winapi::error_box("Puhdater", &format!("Puhdater couldn't start:\n\n{msg}"));
        }
    }
}

/// The window starts hidden and the page shows it after its first paint, so
/// there's never a blank white frame.
#[tauri::command]
fn show(window: tauri::WebviewWindow) {
    let _ = window.show();
    let _ = window.set_focus();
}
