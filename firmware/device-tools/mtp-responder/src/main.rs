mod ffs;
mod protocol;
mod responder;
mod storage;

use crate::responder::MtpResponder;
use crate::storage::StorageManager;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let ffs_dir = PathBuf::from(args.get(1).map(|s| s.as_str()).unwrap_or("/dev/usb-ffs/mtp"));
    let fs_root = PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("/mnt/rescue_root"));
    let state_json = PathBuf::from(args.get(3).map(|s| s.as_str()).unwrap_or("/run/rescue_device.json"));

    let storage = StorageManager::new(fs_root, Some(&state_json));
    eprintln!(
        "[mtp-responder] friendly='{}', serial='{}', storages={:?}, objects={}",
        storage.friendly_name,
        storage.serial,
        storage.get_storage_ids(),
        storage.objects.len()
    );

    let mut ffs = match ffs::open_ffs(&ffs_dir) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("[mtp-responder] open_ffs failed: {e}");
            std::process::exit(1);
        }
    };

    let mut responder = MtpResponder::new(storage);
    if let Err(e) = responder.serve(&mut ffs.ep_out, &mut ffs.ep_in) {
        eprintln!("[mtp-responder] serve exited: {e}");
        std::process::exit(1);
    }
}
