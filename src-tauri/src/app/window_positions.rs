use crate::error::{AppError, AppResult};
use crate::infrastructure::repository::settings_repo::{
    SettingsRepository, SqliteSettingsRepository,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

pub(super) const LAST_KEY: &str = "app.window_last_pos";
pub(super) const FIXED_KEY: &str = "app.window_fixed_pos";
type Point = (f64, f64);

fn parse(value: &str) -> Option<Point> {
    let (x, y) = value.split_once(',')?;
    let point = (x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?);
    (point.0.is_finite() && point.1.is_finite()).then_some(point)
}

struct Coordinates {
    last: Option<Point>,
    fixed: Option<Point>,
}

enum Write {
    Last(String),
    Fixed(String, tokio::sync::oneshot::Sender<AppResult<()>>),
    Mode(String, mpsc::Sender<AppResult<()>>),
    Pinned(bool),
    Flush(mpsc::Sender<()>),
}

pub(crate) struct WindowPositions {
    points: Arc<Mutex<Coordinates>>,
    writes: mpsc::Sender<Write>,
    retry_last: Arc<AtomicBool>,
}

impl WindowPositions {
    pub fn new(last: &str, fixed: &str, repo: SqliteSettingsRepository) -> Self {
        let (writes, queue) = mpsc::channel();
        let retry_last = Arc::new(AtomicBool::new(false));
        let failed = retry_last.clone();
        let points = Arc::new(Mutex::new(Coordinates {
            last: parse(last),
            fixed: parse(fixed),
        }));
        let saved = points.clone();
        std::thread::spawn(move || {
            for write in queue {
                let result = match write {
                    Write::Last(value) => {
                        let result = repo.set(LAST_KEY, &value);
                        if result.is_err() {
                            failed.store(true, Ordering::Relaxed);
                        }
                        result
                    }
                    Write::Fixed(value, reply) => {
                        let result = repo.set(FIXED_KEY, &value);
                        if result.is_ok() {
                            saved.lock().unwrap().fixed = parse(&value);
                        }
                        let _ = reply.send(result.map_err(AppError::from));
                        continue;
                    }
                    Write::Mode(value, reply) => {
                        let _ = reply.send(
                            repo.set("app.window_position_mode", &value)
                                .map_err(AppError::from),
                        );
                        continue;
                    }
                    Write::Pinned(value) => repo.set("app.window_pinned", &value.to_string()),
                    Write::Flush(reply) => {
                        let _ = reply.send(());
                        continue;
                    }
                };
                if let Err(error) = result {
                    crate::error!("Saving window settings: {error}");
                }
            }
        });
        Self {
            points,
            writes,
            retry_last,
        }
    }

    pub fn for_mode(&self, mode: &str) -> Option<Point> {
        match mode {
            "last" => self.points.lock().unwrap().last,
            "fixed" => self.points.lock().unwrap().fixed,
            _ => None,
        }
    }

    fn send(&self, write: Write) -> AppResult<()> {
        self.writes
            .send(write)
            .map_err(|_| AppError::Internal("Window settings writer stopped".into()))
    }

    pub fn remember_last(&self, (x, y): Point) -> AppResult<()> {
        let value = format!("{x:.1},{y:.1}");
        let point = parse(&value);
        let mut points = self.points.lock().unwrap();
        let retry = self.retry_last.swap(false, Ordering::Relaxed);
        if points.last != point || retry {
            self.send(Write::Last(value))?;
            points.last = point;
        }
        Ok(())
    }

    pub fn remember_fixed(
        &self,
        (x, y): Point,
    ) -> AppResult<tokio::sync::oneshot::Receiver<AppResult<()>>> {
        let (reply, done) = tokio::sync::oneshot::channel();
        self.send(Write::Fixed(format!("{x:.1},{y:.1}"), reply))?;
        Ok(done)
    }

    pub fn save_mode(&self, mode: &str) -> AppResult<()> {
        let (reply, done) = mpsc::channel();
        self.send(Write::Mode(mode.to_string(), reply))?;
        done.recv()
            .map_err(|error| AppError::Internal(error.to_string()))?
    }

    pub fn pinned(&self, pinned: bool) -> AppResult<()> {
        self.send(Write::Pinned(pinned))
    }

    pub fn flush(&self) -> AppResult<()> {
        let (reply, done) = mpsc::channel();
        self.send(Write::Flush(reply))?;
        done.recv()
            .map_err(|error| AppError::Internal(error.to_string()))
    }

    pub fn reload(&self, last: &str, fixed: &str) {
        *self.points.lock().unwrap() = Coordinates {
            last: parse(last),
            fixed: parse(fixed),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn rapid_reopen_reads_cache_and_reset_follows_every_queued_save() {
        let conn = Arc::new(Mutex::new(Connection::open_in_memory().unwrap()));
        conn.lock()
            .unwrap()
            .execute_batch("CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();
        let repo = SqliteSettingsRepository::new(conn.clone());
        let positions = WindowPositions::new(
            "10.5, 20",
            "invalid",
            SqliteSettingsRepository::new(conn.clone()),
        );
        assert_eq!(positions.for_mode("last"), Some((10.5, 20.0)));
        assert_eq!(positions.for_mode("fixed"), None);
        let busy_db = conn.lock().unwrap();
        let saved_fixed = positions.remember_fixed((5.0, 6.0)).unwrap();
        for x in 0..20 {
            positions.remember_last((x as f64, -4.18)).unwrap();
            assert_eq!(positions.for_mode("last"), Some((x as f64, -4.2)));
        }
        assert_eq!(positions.for_mode("fixed"), None);
        assert_eq!(positions.for_mode("follow_mouse"), None);
        drop(busy_db);
        saved_fixed.blocking_recv().unwrap().unwrap();
        assert_eq!(positions.for_mode("fixed"), Some((5.0, 6.0)));
        positions.save_mode("fixed").unwrap();
        assert_eq!(
            repo.get("app.window_position_mode").unwrap().as_deref(),
            Some("fixed")
        );
        positions.flush().unwrap();
        assert_eq!(repo.get(LAST_KEY).unwrap().as_deref(), Some("19.0,-4.2"));
        assert_eq!(repo.get(FIXED_KEY).unwrap().as_deref(), Some("5.0,6.0"));

        positions.remember_last((45.0, 100.0)).unwrap();
        positions.pinned(true).unwrap();
        positions.flush().unwrap();
        repo.clear().unwrap();
        let settings = crate::app::setup::load_settings(&repo).unwrap();
        positions.reload(&settings.last_position, &settings.fixed_position);
        assert!(repo.get(LAST_KEY).unwrap().is_none());
        assert!(repo.get(FIXED_KEY).unwrap().is_none());
        assert!(repo.get("app.window_pinned").unwrap().is_none());
        assert_eq!(positions.for_mode("last"), None);
        assert_eq!(positions.for_mode("fixed"), None);
        positions.remember_last((45.0, 100.0)).unwrap();
        positions.flush().unwrap();
        assert_eq!(repo.get(LAST_KEY).unwrap().as_deref(), Some("45.0,100.0"));
    }
}
