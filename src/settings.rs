use std::{
    env, fs, io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    process::{Child, Command, Stdio},
};

#[derive(Clone, Copy, PartialEq)]
pub struct AlertSettings {
    pub enabled: bool,
    pub high: u8,
    pub low: u8,
}

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub cpu: AlertSettings,
    pub ram: AlertSettings,
    pub music: bool,
    pub gravity: bool,
    pub sprites: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cpu: AlertSettings {
                enabled: true,
                high: 85,
                low: 75,
            },
            ram: AlertSettings {
                enabled: true,
                high: 90,
                low: 80,
            },
            music: true,
            gravity: false,
            sprites: None,
        }
    }
}

impl Settings {
    fn path() -> io::Result<PathBuf> {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|dir| dir.join("dog-companion/settings"))
            .ok_or_else(|| io::Error::other("no configuration directory"))
    }

    pub fn load() -> io::Result<Self> {
        match fs::read(Self::path()?) {
            Ok(bytes) => Self::parse(&bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn parse(bytes: &[u8]) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid settings");
        let end = bytes
            .iter()
            .position(|&byte| byte == b'\n')
            .ok_or_else(invalid)?;
        let (header, path) = (&bytes[..end], &bytes[end + 1..]);
        let mut fields = std::str::from_utf8(header)
            .map_err(|_| invalid())?
            .split_whitespace();
        let mut next = || fields.next().and_then(|field| field.parse::<u8>().ok());
        let enabled = |value| match value {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(invalid()),
        };
        let alert = |enabled, high, low| match (high, low) {
            (Some(high), Some(low)) if low <= high && high <= 100 => {
                Ok(AlertSettings { enabled, high, low })
            }
            _ => Err(invalid()),
        };
        let cpu = alert(enabled(next())?, next(), next())?;
        let ram = alert(enabled(next())?, next(), next())?;
        let music = enabled(next())?;
        let gravity = match fields.next() {
            Some(value) => enabled(value.parse().ok())?,
            None => Self::default().gravity,
        };
        if fields.next().is_some() || path.contains(&0) {
            return Err(invalid());
        }
        Ok(Self {
            cpu,
            ram,
            music,
            gravity,
            sprites: (!path.is_empty())
                .then(|| PathBuf::from(std::ffi::OsString::from_vec(path.to_vec()))),
        })
    }

    fn header(&self) -> String {
        format!(
            "{} {} {} {} {} {} {} {}",
            u8::from(self.cpu.enabled),
            self.cpu.high,
            self.cpu.low,
            u8::from(self.ram.enabled),
            self.ram.high,
            self.ram.low,
            u8::from(self.music),
            u8::from(self.gravity),
        )
    }

    pub fn save(&self) -> io::Result<()> {
        let path = Self::path()?;
        fs::create_dir_all(path.parent().unwrap())?;
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut bytes = self.header().into_bytes();
        bytes.push(b'\n');
        if let Some(sprites) = &self.sprites {
            bytes.extend(sprites.as_os_str().as_bytes());
        }
        let result = fs::write(&temporary, bytes).and_then(|()| fs::rename(&temporary, path));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    pub fn open(&self) -> io::Result<Child> {
        let (size, _, argb) = crate::tray::icon();
        let rgba: String = argb
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[a, r, g, b]| format!("{r:02x}{g:02x}{b:02x}{a:02x}"))
            .collect();
        Command::new("python3")
            .args(["-c", include_str!("settings.py"), &self.header()])
            .arg(
                self.sprites
                    .as_deref()
                    .unwrap_or_else(|| std::path::Path::new("")),
            )
            .arg(env::current_exe()?)
            .args([crate::tray::ICON_NAME, &size.to_string(), &rgba])
            .stdout(Stdio::piped())
            .spawn()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_validate_thresholds_and_preserve_path_bytes() {
        let bytes = b"0 85 75 1 98 80 0\n/a path\nwith a newline and \xff";
        let settings = Settings::parse(bytes).unwrap();
        assert!(!settings.cpu.enabled);
        assert!(settings.ram.enabled);
        assert_eq!(settings.ram.high, 98);
        assert!(!settings.music);
        assert!(!settings.gravity);
        let gravity = Settings::parse(b"1 85 75 1 90 80 1 1\n").unwrap();
        assert!(gravity.gravity);
        assert_eq!(gravity.header(), "1 85 75 1 90 80 1 1");
        assert!(Settings::parse(b"1 85 75 1 90 80 1 2\n").is_err());
        assert_eq!(
            settings.sprites.unwrap().as_os_str().as_bytes(),
            b"/a path\nwith a newline and \xff"
        );
        assert!(Settings::parse(b"1 75 85 1 90 80 1\n").is_err());
        assert!(Settings::parse(b"1 101 75 1 90 80 1\n").is_err());
    }
}
