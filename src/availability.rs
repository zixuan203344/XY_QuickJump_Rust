use crate::{
    config::{unique, Entry},
    Groups,
};
use std::{
    collections::HashMap,
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

// The cache is private to a GUI process. Polling the receiver never blocks
// painting, and a slow path does not hold the queue lock during filesystem I/O.
pub struct Availability {
    requests: Sender<String>,
    shares: Sender<String>,
    results: Receiver<(String, bool)>,
    entries: HashMap<String, (Instant, Option<bool>)>,
}
impl Availability {
    pub fn new() -> Self {
        let (tx, results) = mpsc::channel();
        // A batch of stalled UNC requests must not starve local entries.
        Self {
            requests: Self::pool(tx.clone()),
            shares: Self::pool(tx),
            results,
            entries: HashMap::new(),
        }
    }
    fn pool(tx: Sender<(String, bool)>) -> Sender<String> {
        let (requests, jobs) = mpsc::channel::<String>();
        let jobs = Arc::new(Mutex::new(jobs));
        for _ in 0..2 {
            let jobs = jobs.clone();
            let tx = tx.clone();
            std::thread::spawn(move || loop {
                let Ok(path) = jobs.lock().unwrap().recv() else {
                    return;
                };
                let present = crate::target::available(&path);
                if tx.send((path, present)).is_err() {
                    return;
                }
            });
        }
        requests
    }
    pub fn drain(&mut self) -> bool {
        let mut changed = false;
        for (path, present) in self.results.try_iter() {
            self.entries.insert(path, (Instant::now(), Some(present)));
            changed = true;
        }
        changed
    }
    pub fn check(&mut self, groups: &Groups) {
        self.entries
            .retain(|_, (time, done)| done.is_none() || time.elapsed() < Duration::from_secs(5));
        let drives = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        for (i, (_, rows)) in groups.iter().enumerate() {
            if i == 0 || i == 3 {
                continue;
            }
            for row in rows {
                if !self.entries.contains_key(&row.path) {
                    self.entries
                        .insert(row.path.clone(), (Instant::now(), None));
                    let queue = if crate::target::network::possibly_remote(&row.path, drives) {
                        &self.shares
                    } else {
                        &self.requests
                    };
                    let _ = queue.send(row.path.clone());
                }
            }
        }
    }
    pub fn filtered(&self, groups: &Groups) -> (Groups, bool) {
        let mut pending = false;
        let mut visible: Groups = groups
            .iter()
            .enumerate()
            .map(|(i, (label, rows))| {
                let rows = rows
                    .iter()
                    .filter(|entry| {
                        if i == 0 {
                            return true;
                        }
                        match self.entries.get(&entry.path) {
                            Some((_, Some(ok))) => *ok,
                            Some((_, None)) => {
                                pending = true;
                                false
                            }
                            None => false,
                        }
                    })
                    .cloned()
                    .collect::<Vec<Entry>>();
                (label.clone(), rows)
            })
            .collect();
        populate_all(&mut visible);
        (visible, pending)
    }
}

pub fn populate_all(groups: &mut Groups) {
    groups[3].1 = unique(
        groups
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != 3)
            .flat_map(|(_, (_, v))| v.iter().cloned()),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stalled_unc_does_not_suppress_other_paths() {
        let mut cache = Availability::new();
        let good = Entry::plain(r"C:\work".into());
        let slow = Entry::plain(r"\\offline\share".into());
        cache
            .entries
            .insert(good.path.clone(), (Instant::now(), Some(true)));
        cache
            .entries
            .insert(slow.path.clone(), (Instant::now(), None));
        let mut groups = vec![(String::new(), Vec::new()); 5];
        groups[1].1 = vec![slow, good.clone()];
        let (shown, pending) = cache.filtered(&groups);
        assert!(pending);
        assert_eq!(shown[3].1, [good]);
    }
}
