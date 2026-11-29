use serde_json::{Map, Value};
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};

pub mod log;

const FILE: &str = "nowsub.json";
fn read_json(path: &Path) -> io::Result<Option<Value>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn get(root: &Path, key: &str) -> Option<Value> {
    match read_json(&root.join(FILE)) {
        Ok(value) => value?.get(key).cloned(),
        Err(error) => {
            log::warn("config", format_args!("read_failed kind={:?}", error.kind()));
            None
        }
    }
}

pub fn set(root: &Path, key: &str, value: Value) -> io::Result<()> {
    let mut changed = false;
    let result = edit(root, |data| {
        if data.get(key) == Some(&value) {
            return false;
        }
        data.insert(key.into(), value);
        changed = true;
        true
    });
    if let Err(error) = &result {
        log::error("config", format_args!("save_failed section={key} kind={:?}", error.kind()));
    } else if changed && key != "caption-style" && key != "skin-settings" {
        log::info("config", format_args!("saved section={key}"));
    }
    result
}

pub fn edit(root: &Path, change: impl FnOnce(&mut Map<String, Value>) -> bool) -> io::Result<()> {
    fs::create_dir_all(root)?;
    // 本体和服务进程共用设置文件，锁覆盖读取及原子替换。
    let guard = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join(".nowsub-lock"))?;
    fs2::FileExt::lock_exclusive(&guard)?;
    let file = root.join(FILE);
    let mut data = match read_json(&file)? {
        Some(Value::Object(data)) => data,
        Some(_) => return Err(io::Error::new(io::ErrorKind::InvalidData, "nowsub.json 须为对象")),
        None => Map::new(),
    };
    if change(&mut data) {
        let staged = root.join(".nowsub.tmp");
        let result = (|| {
            let output = File::create(&staged)?;
            serde_json::to_writer_pretty(&output, &data)?;
            output.sync_all()?;
            drop(output);
            fs::rename(&staged, &file)
        })();
        if result.is_err() {
            let _ = fs::remove_file(staged);
        }
        result?;
    }
    Ok(())
}
