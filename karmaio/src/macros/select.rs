/// Waits on several futures at once and runs the handler of the first one to
/// complete.
///
/// ```text
/// karmaio::select! {
///     <pattern> = <future> (, if <condition>)? => <handler>,
///     ...
///     (else => <handler>,)?
/// }
/// ```
///
/// `select!` evaluates every condition, then every future expression, and
/// polls the futures of enabled branches concurrently on the current task.
/// When one completes and its output matches its pattern, the other futures
/// are dropped and that branch's handler runs with the pattern's bindings.
/// The value of the handler is the value of `select!`.
///
/// - A branch whose condition is `false` is disabled: its future is still
///   created but never polled.
/// - A branch whose output does not match its pattern is disabled for the
///   rest of the `select!`, and the others keep running.
/// - If every branch is disabled, the `else` handler runs. Without `else`,
///   `select!` panics.
/// - Each poll starts with a randomly chosen branch, so no branch can starve
///   the others. Start with `biased;` to poll in declaration order instead,
///   for example to prioritize a shutdown signal.
///
/// Handlers run after polling, outside any closure, so `return`, `break`,
/// `continue` and `?` act on the enclosing function or loop. Up to 64
/// branches are supported.
///
/// ```
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// use std::time::Duration;
/// use karmaio::time::sleep;
///
/// let winner = karmaio::select! {
///     _ = sleep(Duration::from_millis(50)) => "slow",
///     _ = sleep(Duration::from_millis(1)) => "fast",
/// };
/// assert_eq!(winner, "fast");
/// # });
/// ```
///
/// # Dropped branches and completion-based I/O
///
/// karmaio submits I/O to the kernel up front, so the future of a losing
/// branch may have its operation in flight or already done when it is
/// dropped. Dropping it requests cancellation, and then:
///
/// - **The result is lost.** If the kernel already read bytes, accepted a
///   connection or wrote bytes, that outcome is discarded: the bytes are gone
///   from the stream, the connection is closed, or the write happened without
///   anyone knowing how much of it.
/// - **The buffer is gone.** An owned buffer passed to the dropped operation
///   is not returned.
///
/// So do not let a branch's I/O future lose a race unless losing its result
/// is fine, for example when the whole connection is being shut down.
///
/// To stop an operation and still get its buffer and exact result, cancel it
/// instead of dropping it: wrap it with
/// [`with_cancellation`](crate::runtime::FutureExt::with_cancellation), pin
/// it outside the `select!`, select on `&mut op`, and await `op` after
/// cancelling. The [`runtime`](crate::runtime) module docs show an example.
///
/// # Futurelock
///
/// Selecting on `&mut fut` keeps `fut` alive but not polled while a handler
/// runs. If `fut` holds a resource, such as a lock guard, a semaphore permit
/// or its place in a queue, and the handler awaits something that needs that
/// resource, the task deadlocks: the handler waits for `fut`, which only makes
/// progress when polled. Drop `fut` before awaiting in the handler, or spawn
/// the work so it is polled on its own.
#[macro_export]
#[cfg_attr(docsrs, doc(cfg(feature = "macros")))]
macro_rules! select {
    ($($input:tt)*) => {
        $crate::__private::select!($crate; $($input)*)
    };
}
