use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

type Write<T> = Arc<dyn Fn(T) -> Result<(), String> + Send + Sync>;

pub struct PrefsWriter<T: Send + 'static> {
    tx: Option<Sender<T>>,
    write: Write<T>,
    worker: Option<JoinHandle<()>>,
}

impl<T: Send + 'static> PrefsWriter<T> {
    pub fn spawn(name: &str, write: impl Fn(T) -> Result<(), String> + Send + Sync + 'static) -> PrefsWriter<T> {
        let write: Write<T> = Arc::new(write);
        let worker_write = write.clone();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new().name(name.to_string()).spawn(move || drain(&rx, worker_write.as_ref())).ok();
        PrefsWriter { tx: worker.is_some().then_some(tx), write, worker }
    }

    pub fn send(&self, value: T) {
        let unsent = match &self.tx {
            Some(tx) => match tx.send(value) {
                Ok(()) => return,
                Err(mpsc::SendError(value)) => value,
            },
            None => value,
        };
        report((self.write)(unsent));
    }
}

impl<T: Send + 'static> Drop for PrefsWriter<T> {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn drain<T>(rx: &Receiver<T>, write: &(dyn Fn(T) -> Result<(), String> + Send + Sync)) {
    while let Ok(mut value) = rx.recv() {
        while let Ok(newer) = rx.try_recv() {
            value = newer;
        }
        report(write(value));
    }
}

fn report(result: Result<(), String>) {
    if let Err(message) = result {
        eprintln!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn queued_values_keep_their_order_and_the_newest_wins() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let writer = PrefsWriter::spawn("feeder-test-prefs", move |value: u32| {
            sink.lock().unwrap().push(value);
            Ok(())
        });
        writer.send(1);
        writer.send(2);
        writer.send(3);
        drop(writer);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.last(), Some(&3), "{seen:?}");
        assert!(seen.windows(2).all(|pair| pair[0] < pair[1]), "{seen:?}");
    }
}
