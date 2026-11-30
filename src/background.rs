use std::sync::mpsc::{self, Receiver};
use std::thread;

pub fn in_background<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(job());
    });
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_background_sends_the_job_result() {
        assert_eq!(in_background(|| 2 + 2).recv().unwrap(), 4);
    }
}
