/// Waits on several futures at once and returns all of their outputs.
///
/// The futures run concurrently on the current task, not in parallel: use
/// [`spawn_local`](crate::runtime::spawn_local) or a
/// [`JoinSet`](crate::runtime::JoinSet) to run work as separate tasks.
/// Arguments may be anything that implements [`IntoFuture`].
///
/// The output is a tuple with one element per future, in argument order.
///
/// Each poll starts with a different future, so one that is always ready
/// cannot starve the others. Start with `biased;` to always poll in argument
/// order instead.
///
/// ```
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// let (a, b) = karmaio::join!(async { 1 }, async { "two" });
/// assert_eq!((a, b), (1, "two"));
/// # });
/// ```
///
/// [`IntoFuture`]: std::future::IntoFuture
#[macro_export]
#[cfg_attr(docsrs, doc(cfg(feature = "macros")))]
macro_rules! join {
    ($($input:tt)*) => {
        $crate::__private::join!($crate; $($input)*)
    };
}

/// Waits on several fallible futures at once and returns all of their values,
/// or the first error.
///
/// Like [`join!`], but every future must output a `Result` with the same
/// error type. As soon as one of them fails, `try_join!` returns that error
/// and drops the others. Otherwise it returns `Ok` with a tuple of the values.
///
/// ```
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// async fn parse(s: &str) -> Result<i32, std::num::ParseIntError> {
///     s.parse()
/// }
///
/// assert_eq!(karmaio::try_join!(parse("1"), parse("2")), Ok((1, 2)));
/// assert!(karmaio::try_join!(parse("1"), parse("x")).is_err());
/// # });
/// ```
#[macro_export]
#[cfg_attr(docsrs, doc(cfg(feature = "macros")))]
macro_rules! try_join {
    ($($input:tt)*) => {
        $crate::__private::try_join!($crate; $($input)*)
    };
}
