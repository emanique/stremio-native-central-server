use std::any::Any;

use futures::future;
use stremio_derive::Model;
use url::Url;

use crate::{
    models::{
        ctx::Ctx,
        streaming_server::{PlaybackDevice, StreamingServer},
    },
    runtime::{
        msg::{Action, ActionCtx, ActionStreamingServer},
        EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture,
    },
    types::{
        addon::{Descriptor, Manifest},
        profile::Profile,
        streaming_server::{
            DeviceInfo, DownloadInfo, NetworkInfo, Settings as StreamingServerSettings,
            SettingsResponse,
        },
    },
    unit_tests::{addon_fixture, default_fetch_handler, Request, TestEnv, FETCH_HANDLER},
};

const STREAMING_SERVER_URL: &str = "http://127.0.0.1:11470";
const SERVER_ADDON_URL: &str = "http://127.0.0.1:11470/myplaylist/manifest.json";
const SERVER_ADDON_ID: &str = "org.stremio.myplaylist";

#[derive(Model, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    streaming_server: StreamingServer,
}

fn server_addon_manifest() -> Manifest {
    Manifest {
        id: SERVER_ADDON_ID.to_owned(),
        name: "MyPlaylist".to_owned(),
        ..addon_fixture(SERVER_ADDON_URL).manifest
    }
}

fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    match request {
        Request { url, method, .. } if method == "GET" && url == "http://127.0.0.1:11470/settings" => {
            future::ok(Box::new(SettingsResponse {
                base_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
                values: StreamingServerSettings {
                    app_path: String::new(),
                    cache_root: String::new(),
                    server_version: String::new(),
                    cache_size: None,
                    bt_max_connections: 0,
                    bt_handshake_timeout: 0,
                    bt_request_timeout: 0,
                    bt_download_speed_soft_limit: 0.0,
                    bt_download_speed_hard_limit: 0.0,
                    bt_min_peers_for_stable: 0,
                    proxy_streams_enabled: false,
                    remote_https: None,
                    transcode_profile: None,
                },
                options: vec![],
            }) as Box<dyn Any + Send>)
            .boxed_env()
        }
        Request { url, .. } if url == SERVER_ADDON_URL => {
            future::ok(Box::new(server_addon_manifest()) as Box<dyn Any + Send>).boxed_env()
        }
        Request { url, .. } if url == "http://127.0.0.1:11470/casting" => {
            future::ok(Box::<Vec<PlaybackDevice>>::default() as Box<dyn Any + Send>).boxed_env()
        }
        Request { url, .. } if url == "http://127.0.0.1:11470/network-info" => {
            future::ok(Box::new(NetworkInfo {
                available_interfaces: vec![],
            }) as Box<dyn Any + Send>)
            .boxed_env()
        }
        Request { url, .. } if url == "http://127.0.0.1:11470/device-info" => {
            future::ok(Box::new(DeviceInfo {
                available_hardware_accelerations: vec![],
            }) as Box<dyn Any + Send>)
            .boxed_env()
        }
        Request { url, .. } if url.starts_with("http://127.0.0.1:11470/downloader") => {
            future::ok(Box::<Vec<DownloadInfo>>::default() as Box<dyn Any + Send>).boxed_env()
        }
        _ => default_fetch_handler(request),
    }
}

fn reload_with_addons(addons: Vec<Descriptor>) -> Vec<Descriptor> {
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let profile = Profile {
        addons,
        ..Default::default()
    };
    let (streaming_server, ..) = StreamingServer::new::<TestEnv>(&profile);
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile,
                ..Default::default()
            },
            streaming_server,
        },
        vec![],
        1000,
    );
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::StreamingServer(ActionStreamingServer::Reload),
        })
    });
    let addons = runtime.model().unwrap().ctx.profile.addons.to_owned();
    addons
}

#[test]
fn server_addon_is_installed_when_the_server_loads() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let addons = reload_with_addons(vec![]);
    assert_eq!(
        addons
            .iter()
            .map(|addon| (addon.manifest.id.as_str(), addon.transport_url.as_str()))
            .collect::<Vec<_>>(),
        vec![(SERVER_ADDON_ID, SERVER_ADDON_URL)],
        "the server's add-on is installed"
    );
}

#[test]
fn server_addon_from_a_previous_server_is_replaced() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let other = addon_fixture("https://other_addon");
    let previous_server = Descriptor {
        manifest: Manifest {
            id: SERVER_ADDON_ID.to_owned(),
            ..addon_fixture("http://192.168.0.10:11470/myplaylist/manifest.json").manifest
        },
        ..addon_fixture("http://192.168.0.10:11470/myplaylist/manifest.json")
    };
    let addons = reload_with_addons(vec![other.to_owned(), previous_server]);
    assert_eq!(
        addons
            .iter()
            .map(|addon| addon.transport_url.as_str())
            .collect::<Vec<_>>(),
        vec!["https://other_addon/", SERVER_ADDON_URL],
        "other add-ons stay and the previous server's add-on is replaced"
    );
}

#[test]
fn server_addon_is_given_to_the_next_account() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let profile = Profile::default();
    let (streaming_server, ..) = StreamingServer::new::<TestEnv>(&profile);
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile,
                ..Default::default()
            },
            streaming_server,
        },
        vec![],
        1000,
    );
    let has_server_addon = || {
        let model = runtime.model().unwrap();
        let addons = &model.ctx.profile.addons;
        addons
            .iter()
            .filter(|addon| addon.transport_url.as_str() == SERVER_ADDON_URL)
            .count()
    };
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::StreamingServer(ActionStreamingServer::Reload),
        })
    });
    assert_eq!(has_server_addon(), 1, "installed when the server loads");
    // What a login, a logout and a profile switch do: the add-ons of the account replace all.
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UninstallAddon(Descriptor {
                manifest: server_addon_manifest(),
                ..addon_fixture(SERVER_ADDON_URL)
            })),
        })
    });
    assert_eq!(has_server_addon(), 1, "given back when it is missing");
}
