use jni::objects::{JByteArray, JClass, JIntArray, JObject, JString, JValue};
use jni::sys::{jint, jlong, jstring};
use jni::JNIEnv;
use rk_rescue_core::profile::ProfileStore;
use rk_rescue_core::protocol::adb_helper::{self, AdbSigner};
use rk_rescue_core::protocol::mtp_client::MtpClient;
use rk_rescue_core::usb::{self, DeviceMode, UsbInterfaceDesc};
use serde::Serialize;
use std::fs::File;
use std::io::{Cursor, Write};
use std::os::unix::io::FromRawFd;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

static CANCEL_FLAG: AtomicBool = AtomicBool::new(false);

#[derive(Serialize)]
struct ApiResponse<T: Serialize> {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn ok_json<T: Serialize>(env: &mut JNIEnv, data: T) -> jstring {
    let resp = ApiResponse {
        ok: true,
        data: Some(data),
        error: None,
    };
    to_jstring(env, &serde_json::to_string(&resp).unwrap_or_else(|e| {
        format!(r#"{{"ok":false,"error":"serialize: {e}"}}"#)
    }))
}

fn err_json(env: &mut JNIEnv, msg: String) -> jstring {
    let resp: ApiResponse<()> = ApiResponse {
        ok: false,
        data: None,
        error: Some(msg),
    };
    to_jstring(env, &serde_json::to_string(&resp).unwrap_or_else(|_| {
        r#"{"ok":false,"error":"serialization error"}"#.to_string()
    }))
}

fn to_jstring(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s)
        .map(|js| js.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn run_json<'local, T: Serialize, F>(env: &mut JNIEnv<'local>, f: F) -> jstring
where
    F: FnOnce(&mut JNIEnv<'local>) -> Result<T, String>,
{
    let result = catch_unwind(AssertUnwindSafe(|| f(env)));
    match result {
        Ok(Ok(data)) => ok_json(env, data),
        Ok(Err(e)) => err_json(env, e),
        Err(payload) => {
            let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "unknown panic".to_string()
            };
            err_json(env, format!("panic: {msg}"))
        }
    }
}

fn get_opt_string(env: &mut JNIEnv, s: &JString) -> Result<Option<String>, String> {
    if s.is_null() {
        return Ok(None);
    }
    let val: String = env
        .get_string(s)
        .map_err(|e| format!("JNI get_string: {e}"))?
        .into();
    if val.is_empty() {
        Ok(None)
    } else {
        Ok(Some(val))
    }
}

fn get_req_string(env: &mut JNIEnv, s: &JString, name: &str) -> Result<String, String> {
    if s.is_null() {
        return Err(format!("Missing required string argument: {name}"));
    }
    env.get_string(s)
        .map(|js| js.into())
        .map_err(|e| format!("JNI get_string({name}): {e}"))
}

fn get_bytes(env: &JNIEnv, arr: &JByteArray) -> Result<Vec<u8>, String> {
    if arr.is_null() {
        return Err("Null byte array".into());
    }
    env.convert_byte_array(arr)
        .map_err(|e| format!("JNI convert_byte_array: {e}"))
}

fn mode_name(mode: DeviceMode) -> &'static str {
    match mode {
        DeviceMode::StockAdb => "StockAdb",
        DeviceMode::Loader => "Loader",
        DeviceMode::Maskrom => "Maskrom",
        DeviceMode::Fastboot => "Fastboot",
        DeviceMode::RescueMtpAdb => "RescueMtpAdb",
    }
}

#[derive(Serialize)]
struct ProfileDto {
    id: String,
    #[serde(rename = "displayName")]
    display_name: String,
    soc: String,
    extends: Option<String>,
    #[serde(rename = "maskromPids")]
    maskrom_pids: Vec<String>,
    notes: Option<String>,
}

#[derive(Serialize)]
struct DeviceInfoDto {
    mode: String,
    vid: u16,
    pid: u16,
    #[serde(rename = "bcdUsb")]
    bcd_usb: u16,
    product: Option<String>,
    serial: Option<String>,
}

#[derive(Serialize)]
struct LoaderStageDto {
    #[serde(rename = "chipInfo")]
    chip_info: Option<String>,
    #[serde(rename = "profileId")]
    profile_id: Option<String>,
}

#[derive(Serialize)]
struct ProfileMatchDto {
    #[serde(rename = "profileId")]
    profile_id: String,
    #[serde(rename = "displayName")]
    display_name: String,
}

#[derive(Serialize)]
struct StorageDto {
    #[serde(rename = "storageId")]
    storage_id: u32,
    description: String,
    #[serde(rename = "maxCapacity")]
    max_capacity: u64,
    #[serde(rename = "freeSpace")]
    free_space: u64,
}

#[derive(Serialize)]
struct MtpEntryDto {
    handle: u32,
    #[serde(rename = "storageId")]
    storage_id: u32,
    parent: u32,
    #[serde(rename = "isDir")]
    is_dir: bool,
    #[serde(rename = "readOnly")]
    read_only: bool,
    name: String,
    #[serde(rename = "fullPath")]
    full_path: String,
    size: u64,
}

#[derive(Serialize)]
struct PullResultDto {
    bytes: u64,
    sha256: String,
}

#[derive(Serialize)]
struct HandleDto {
    handle: u32,
}

struct JniBootProgress<'a, 'c, 'local> {
    env: &'a mut JNIEnv<'local>,
    cb: &'c JObject<'local>,
}

impl<'a, 'c, 'local> JniBootProgress<'a, 'c, 'local> {
    fn emit(&mut self, percent: u8, message: &str) {
        if self.cb.is_null() {
            return;
        }
        let Ok(jmsg) = self.env.new_string(message) else {
            return;
        };
        let res = self.env.call_method(
            self.cb,
            "onProgress",
            "(ILjava/lang/String;)V",
            &[JValue::Int(percent as jint), JValue::Object(&jmsg)],
        );
        if res.is_err() {
            let _ = self.env.exception_clear();
        }
    }
}

struct JniTransferProgress<'a, 'c, 'local> {
    env: &'a mut JNIEnv<'local>,
    cb: &'c JObject<'local>,
}

impl<'a, 'c, 'local> JniTransferProgress<'a, 'c, 'local> {
    fn emit(&mut self, transferred: u64, total: u64) {
        if self.cb.is_null() {
            return;
        }
        let res = self.env.call_method(
            self.cb,
            "onProgress",
            "(JJ)V",
            &[
                JValue::Long(transferred as jlong),
                JValue::Long(total as jlong),
            ],
        );
        if res.is_err() {
            let _ = self.env.exception_clear();
        }
    }
}

struct JniAdbSigner<'a, 'c, 'local> {
    env: &'a mut JNIEnv<'local>,
    bridge: &'c JObject<'local>,
}

impl<'a, 'c, 'local> AdbSigner for JniAdbSigner<'a, 'c, 'local> {
    fn sign_token(&mut self, token: &[u8]) -> Result<Vec<u8>, String> {
        let jtoken = self
            .env
            .byte_array_from_slice(token)
            .map_err(|e| format!("JNI byte_array_from_slice: {e}"))?;
        let val = self
            .env
            .call_method(
                self.bridge,
                "signToken",
                "([B)[B",
                &[JValue::Object(&jtoken)],
            )
            .map_err(|e| {
                let _ = self.env.exception_clear();
                format!("AdbAuthBridge.signToken failed: {e}")
            })?;
        let obj = val
            .l()
            .map_err(|e| format!("signToken return conversion: {e}"))?;
        let arr = JByteArray::from(obj);
        get_bytes(self.env, &arr)
    }

    fn public_key_adb(&mut self) -> Result<Vec<u8>, String> {
        let val = self
            .env
            .call_method(self.bridge, "getAdbPublicKeyBytes", "()[B", &[])
            .map_err(|e| {
                let _ = self.env.exception_clear();
                format!("AdbAuthBridge.getAdbPublicKeyBytes failed: {e}")
            })?;
        let obj = val
            .l()
            .map_err(|e| format!("getAdbPublicKeyBytes return conversion: {e}"))?;
        let arr = JByteArray::from(obj);
        get_bytes(self.env, &arr)
    }
}

fn entry_to_dto(e: rk_rescue_core::protocol::mtp_client::MtpRemoteEntry) -> MtpEntryDto {
    MtpEntryDto {
        handle: e.handle,
        storage_id: e.storage_id,
        parent: e.parent,
        is_dir: e.is_dir,
        read_only: e.read_only,
        name: e.name,
        full_path: e.full_path,
        size: e.size,
    }
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeListProfiles(
    mut env: JNIEnv,
    _class: JClass,
    profiles_dir: JString,
) -> jstring {
    run_json(&mut env, |env| {
        let dir = get_req_string(env, &profiles_dir, "profilesDir")?;
        let store = ProfileStore::load(Path::new(&dir))?;
        let out: Vec<ProfileDto> = store
            .profiles
            .into_iter()
            .map(|p| ProfileDto {
                id: p.id,
                display_name: p.display_name,
                soc: p.soc,
                extends: p.extends,
                maskrom_pids: p.maskrom_pids,
                notes: p.notes,
            })
            .collect();
        Ok(out)
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeInspectDevice(
    mut env: JNIEnv,
    _class: JClass,
    raw_desc: JByteArray,
    manufacturer: JString,
    product: JString,
    serial: JString,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let mfg = get_opt_string(env, &manufacturer)?;
        let prod = get_opt_string(env, &product)?;
        let ser = get_opt_string(env, &serial)?;
        let dev = usb::parse_raw_descriptors(&raw, mfg, prod, ser)?;
        Ok(DeviceInfoDto {
            mode: mode_name(dev.mode).to_string(),
            vid: dev.vid,
            pid: dev.pid,
            bcd_usb: dev.bcd_usb,
            product: dev.product,
            serial: dev.serial,
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeClassifyHint(
    mut env: JNIEnv,
    _class: JClass,
    vid: jint,
    pid: jint,
    iface_triples: JIntArray,
) -> jstring {
    run_json(&mut env, |env| {
        let mut ifaces = Vec::new();
        if !iface_triples.is_null() {
            let len = env
                .get_array_length(&iface_triples)
                .map_err(|e| format!("get_array_length: {e}"))? as usize;
            let mut buf = vec![0i32; len];
            env.get_int_array_region(&iface_triples, 0, &mut buf)
                .map_err(|e| format!("get_int_array_region: {e}"))?;
            for (idx, chunk) in buf.chunks_exact(3).enumerate() {
                ifaces.push(UsbInterfaceDesc {
                    iface_num: idx as u8,
                    class: chunk[0] as u8,
                    subclass: chunk[1] as u8,
                    protocol: chunk[2] as u8,
                    num_endpoints: 0,
                    ep_in: None,
                    ep_out: None,
                });
            }
        }
        let mode = usb::classify_rockchip_device(vid as u16, pid as u16, 0x0200, &ifaces)
            .ok_or_else(|| format!("Unsupported USB device {:04x}:{:04x}", vid as u16, pid as u16))?;
        Ok(DeviceInfoDto {
            mode: mode_name(mode).to_string(),
            vid: vid as u16,
            pid: pid as u16,
            bcd_usb: 0,
            product: None,
            serial: None,
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeStageStockAdbToLoader<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    fd: jint,
    raw_desc: JByteArray<'local>,
    manufacturer: JString<'local>,
    product: JString<'local>,
    serial: JString<'local>,
    auth_bridge: JObject<'local>,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let mfg = get_opt_string(env, &manufacturer)?;
        let prod = get_opt_string(env, &product)?;
        let ser = get_opt_string(env, &serial)?;
        let (dev, mut handle) = usb::android::open_borrowed_fd(fd, &raw, mfg, prod, ser)?;
        if auth_bridge.is_null() {
            adb_helper::reboot_with_handle(&dev, &mut *handle, "loader", None)?;
        } else {
            let mut signer = JniAdbSigner {
                env,
                bridge: &auth_bridge,
            };
            adb_helper::reboot_with_handle(&dev, &mut *handle, "loader", Some(&mut signer))?;
        }
        Ok(serde_json::json!({ "rebooted": true }))
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeStageLoaderToMaskrom(
    mut env: JNIEnv,
    _class: JClass,
    fd: jint,
    raw_desc: JByteArray,
    profiles_dir: JString,
    explicit_profile: JString,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let pdir = get_req_string(env, &profiles_dir, "profilesDir")?;
        let explicit = get_opt_string(env, &explicit_profile)?;
        let store = ProfileStore::load(Path::new(&pdir))?;
        let (dev, mut handle) = usb::android::open_borrowed_fd(fd, &raw, None, None, None)?;
        let (chip_info, profile_id) =
            rk_rescue_core::stage_loader_to_maskrom(&dev, &mut *handle, &store, explicit.as_deref())?;
        Ok(LoaderStageDto {
            chip_info,
            profile_id,
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeStageMaskromUpload<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    fd: jint,
    raw_desc: JByteArray<'local>,
    profiles_dir: JString<'local>,
    profile_id: JString<'local>,
    progress_cb: JObject<'local>,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let pdir = get_req_string(env, &profiles_dir, "profilesDir")?;
        let pid = get_opt_string(env, &profile_id)?;
        let store = ProfileStore::load(Path::new(&pdir))?;
        let (dev, mut handle) = usb::android::open_borrowed_fd(fd, &raw, None, None, None)?;
        let mut cb = JniBootProgress {
            env,
            cb: &progress_cb,
        };
        let prof = rk_rescue_core::stage_maskrom_upload(
            &dev,
            &mut *handle,
            &store,
            pid.as_deref(),
            |prog| cb.emit(prog.percent, &prog.message),
        )?;
        Ok(ProfileMatchDto {
            profile_id: prof.id,
            display_name: prof.display_name,
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeStageFastbootBoot<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    fd: jint,
    raw_desc: JByteArray<'local>,
    profiles_dir: JString<'local>,
    profile_id: JString<'local>,
    progress_cb: JObject<'local>,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let pdir = get_req_string(env, &profiles_dir, "profilesDir")?;
        let pid = get_opt_string(env, &profile_id)?;
        let store = ProfileStore::load(Path::new(&pdir))?;
        let (dev, mut handle) = usb::android::open_borrowed_fd(fd, &raw, None, None, None)?;
        let mut cb = JniBootProgress {
            env,
            cb: &progress_cb,
        };
        let prof = rk_rescue_core::stage_fastboot_boot(
            &dev,
            &mut *handle,
            &store,
            pid.as_deref(),
            |prog| cb.emit(prog.percent, &prog.message),
        )?;
        Ok(ProfileMatchDto {
            profile_id: prof.id,
            display_name: prof.display_name,
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeMtpListStorages(
    mut env: JNIEnv,
    _class: JClass,
    fd: jint,
    raw_desc: JByteArray,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let (dev, handle) = usb::android::open_borrowed_fd(fd, &raw, None, None, None)?;
        let mut cli = MtpClient::from_handle(&dev, handle)?;
        let out: Vec<StorageDto> = cli
            .list_storages()?
            .into_iter()
            .map(|s| StorageDto {
                storage_id: s.storage_id,
                description: s.description,
                max_capacity: s.max_capacity,
                free_space: s.free_space,
            })
            .collect();
        Ok(out)
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeMtpListPath(
    mut env: JNIEnv,
    _class: JClass,
    fd: jint,
    raw_desc: JByteArray,
    remote_path: JString,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let path = get_opt_string(env, &remote_path)?.unwrap_or_default();
        let (dev, handle) = usb::android::open_borrowed_fd(fd, &raw, None, None, None)?;
        let mut cli = MtpClient::from_handle(&dev, handle)?;
        let out: Vec<MtpEntryDto> = cli.list_path(&path)?.into_iter().map(entry_to_dto).collect();
        Ok(out)
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeMtpListChildren(
    mut env: JNIEnv,
    _class: JClass,
    fd: jint,
    raw_desc: JByteArray,
    storage_id: jlong,
    parent_handle: jlong,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let (dev, handle) = usb::android::open_borrowed_fd(fd, &raw, None, None, None)?;
        let mut cli = MtpClient::from_handle(&dev, handle)?;
        let out: Vec<MtpEntryDto> = cli
            .list_children(storage_id as u32, parent_handle as u32)?
            .into_iter()
            .map(entry_to_dto)
            .collect();
        Ok(out)
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeMtpPullToFd<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    usb_fd: jint,
    raw_desc: JByteArray<'local>,
    object_handle: jlong,
    total_size: jlong,
    out_detached_fd: jint,
    progress_cb: JObject<'local>,
) -> jstring {
    run_json(&mut env, |env| {
        if out_detached_fd < 0 {
            return Err(format!("Invalid output detached fd: {out_detached_fd}"));
        }
        // Take ownership immediately so even early errors close the detached fd cleanly.
        let mut out_file = unsafe { File::from_raw_fd(out_detached_fd) };
        let raw = get_bytes(env, &raw_desc)?;
        let (dev, handle) = usb::android::open_borrowed_fd(usb_fd, &raw, None, None, None)?;
        let mut cli = MtpClient::from_handle(&dev, handle)?;
        CANCEL_FLAG.store(false, Ordering::Relaxed);
        let mut cb = JniTransferProgress {
            env,
            cb: &progress_cb,
        };
        let (bytes, sha256) = cli.pull_to_writer_with_progress(
            object_handle as u32,
            0,
            None,
            total_size.max(0) as u64,
            &mut out_file,
            Some(&CANCEL_FLAG),
            |done, total| cb.emit(done, total),
        )?;
        let _ = out_file.flush();
        Ok(PullResultDto { bytes, sha256 })
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeMtpUploadFromFd<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    usb_fd: jint,
    raw_desc: JByteArray<'local>,
    storage_id: jlong,
    parent_handle: jlong,
    file_name: JString<'local>,
    file_size: jlong,
    in_detached_fd: jint,
    progress_cb: JObject<'local>,
) -> jstring {
    run_json(&mut env, |env| {
        if in_detached_fd < 0 {
            return Err(format!("Invalid input detached fd: {in_detached_fd}"));
        }
        let mut in_file = unsafe { File::from_raw_fd(in_detached_fd) };
        let raw = get_bytes(env, &raw_desc)?;
        let name = get_req_string(env, &file_name, "fileName")?;
        let (dev, handle) = usb::android::open_borrowed_fd(usb_fd, &raw, None, None, None)?;
        let mut cli = MtpClient::from_handle(&dev, handle)?;
        CANCEL_FLAG.store(false, Ordering::Relaxed);
        let mut cb = JniTransferProgress {
            env,
            cb: &progress_cb,
        };
        let new_handle = cli.upload_from_reader(
            storage_id as u32,
            parent_handle as u32,
            &name,
            file_size.max(0) as u64,
            &mut in_file,
            Some(&CANCEL_FLAG),
            |done, total| cb.emit(done, total),
        )?;
        Ok(HandleDto { handle: new_handle })
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeMtpReadText(
    mut env: JNIEnv,
    _class: JClass,
    usb_fd: jint,
    raw_desc: JByteArray,
    object_handle: jlong,
    max_bytes: jlong,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let (dev, handle) = usb::android::open_borrowed_fd(usb_fd, &raw, None, None, None)?;
        let mut cli = MtpClient::from_handle(&dev, handle)?;
        let limit = max_bytes.max(1).min(2 * 1024 * 1024) as u64;
        let mut buf = Vec::new();
        cli.pull_to_writer_with_progress(
            object_handle as u32,
            0,
            Some(limit),
            limit,
            &mut buf,
            None,
            |_, _| {},
        )?;
        Ok(String::from_utf8_lossy(&buf).to_string())
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeMtpWriteText(
    mut env: JNIEnv,
    _class: JClass,
    usb_fd: jint,
    raw_desc: JByteArray,
    storage_id: jlong,
    parent_handle: jlong,
    file_name: JString,
    content: JString,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let name = get_req_string(env, &file_name, "fileName")?;
        let text = get_opt_string(env, &content)?.unwrap_or_default();
        let bytes = text.into_bytes();
        let len = bytes.len() as u64;
        let (dev, handle) = usb::android::open_borrowed_fd(usb_fd, &raw, None, None, None)?;
        let mut cli = MtpClient::from_handle(&dev, handle)?;
        let mut cursor = Cursor::new(bytes);
        let h = cli.upload_from_reader(
            storage_id as u32,
            parent_handle as u32,
            &name,
            len,
            &mut cursor,
            None,
            |_, _| {},
        )?;
        Ok(HandleDto { handle: h })
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeMtpMkdir(
    mut env: JNIEnv,
    _class: JClass,
    usb_fd: jint,
    raw_desc: JByteArray,
    storage_id: jlong,
    parent_handle: jlong,
    dir_name: JString,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let name = get_req_string(env, &dir_name, "dirName")?;
        let (dev, handle) = usb::android::open_borrowed_fd(usb_fd, &raw, None, None, None)?;
        let mut cli = MtpClient::from_handle(&dev, handle)?;
        let h = cli.mkdir(storage_id as u32, parent_handle as u32, &name)?;
        Ok(HandleDto { handle: h })
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeMtpDelete(
    mut env: JNIEnv,
    _class: JClass,
    usb_fd: jint,
    raw_desc: JByteArray,
    object_handle: jlong,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let (dev, handle) = usb::android::open_borrowed_fd(usb_fd, &raw, None, None, None)?;
        let mut cli = MtpClient::from_handle(&dev, handle)?;
        cli.delete_object(object_handle as u32)?;
        Ok(serde_json::json!({ "deleted": true }))
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeMtpRename(
    mut env: JNIEnv,
    _class: JClass,
    usb_fd: jint,
    raw_desc: JByteArray,
    object_handle: jlong,
    new_name: JString,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let name = get_req_string(env, &new_name, "newName")?;
        let (dev, handle) = usb::android::open_borrowed_fd(usb_fd, &raw, None, None, None)?;
        let mut cli = MtpClient::from_handle(&dev, handle)?;
        cli.rename_object(object_handle as u32, &name)?;
        Ok(serde_json::json!({ "renamed": true }))
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeAdbShell(
    mut env: JNIEnv,
    _class: JClass,
    usb_fd: jint,
    raw_desc: JByteArray,
    command: JString,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let cmd = get_req_string(env, &command, "command")?;
        let (dev, mut handle) = usb::android::open_borrowed_fd(usb_fd, &raw, None, None, None)?;
        let out = adb_helper::rescue_shell_with_handle(&dev, &mut *handle, &cmd)?;
        Ok(out)
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeAdbReboot(
    mut env: JNIEnv,
    _class: JClass,
    usb_fd: jint,
    raw_desc: JByteArray,
    mode: JString,
) -> jstring {
    run_json(&mut env, |env| {
        let raw = get_bytes(env, &raw_desc)?;
        let m = get_opt_string(env, &mode)?.unwrap_or_else(|| "normal".to_string());
        let (dev, mut handle) = usb::android::open_borrowed_fd(usb_fd, &raw, None, None, None)?;
        let _ = adb_helper::rescue_shell_with_handle(
            &dev,
            &mut *handle,
            &format!("rescue-ctl reboot {m}"),
        );
        Ok(serde_json::json!({ "rebooted": true }))
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeCancelTransfer(
    _env: JNIEnv,
    _class: JClass,
) {
    CANCEL_FLAG.store(true, Ordering::Relaxed);
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeResetCancel(
    _env: JNIEnv,
    _class: JClass,
) {
    CANCEL_FLAG.store(false, Ordering::Relaxed);
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeInspectLocalAmr(
    mut env: JNIEnv,
    _class: JClass,
    detached_fd: jint,
    file_size: jlong,
) -> jstring {
    run_json(&mut env, |_env| {
        if detached_fd < 0 {
            return Err(format!("Invalid detached fd: {detached_fd}"));
        }
        let f = unsafe { File::from_raw_fd(detached_fd) };
        let known = if file_size > 0 { file_size as u64 } else { 0 };
        let prev = pen_pm_core::inspect_amr_reader(f, known)?;
        Ok(prev)
    })
}

#[no_mangle]
pub extern "system" fn Java_me_codingxiaoheng_pentoolbox_core_NativeBridge_nativeListBlacklist(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    run_json(&mut env, |_env| Ok(pen_pm_core::list_blacklist()))
}
