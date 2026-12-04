// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::PathBuf;

use crate::{ast, ds::Value};


pub struct RmInfo {
  pub path: String,
  pub name: String,
}


pub fn rm(info: RmInfo) -> Result<(), String> {
  let path = info.path;
  let name = info.name;
  let proj_path = if path.is_empty() {
    std::env::current_dir().map_err(|e| e.to_string())?
  } else {
    PathBuf::from(path)
  };

  let conf_path = proj_path.join("qw.conf");
  if !conf_path.exists() {
    return Err("could not find `qw.conf`.".to_string());
  }

  let mfd = match ast::Module::new(conf_path.to_str().unwrap()) {
    Ok(r) => r,
    Err(e) => return Err(format!("{}", e)),
  };
  
  let mut conf = Value::load_file(&mfd)?;

  if let Value::Stc(ref mut stc) = conf {
    let mut found = false;
    for field in &mut stc.subs {
      if field.name == "onerepo" {
        if let Value::Stc(ref mut repos) = field.kind {
          let orig_len = repos.subs.len();
          repos.subs.retain(|repo| repo.name != name);
          if repos.subs.len() == orig_len {
            println!("dependency '{}' not found in `qw.conf`.", name);
            return Ok(());
          }
        }
        found = true;
        break;
      }
    }
    if !found {
      return Err("could not find `onerepo` section in `qw.conf`.".to_string());
    }
  }

  conf.save_file(conf_path.to_str().unwrap_or("").to_string())?;
  println!("removed dependency '{}' from `qw.conf`.", name);

  Ok(())
}
