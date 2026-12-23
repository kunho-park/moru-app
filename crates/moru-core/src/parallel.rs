//! Work spread over every core with rayon, and the same calls one after the
//! other where a program has a single thread.

#[cfg(feature = "native")]
pub(crate) use rayon::{current_num_threads, prelude::*};

#[cfg(not(feature = "native"))]
pub(crate) use alone::*;

#[cfg(not(feature = "native"))]
mod alone {
    pub(crate) fn current_num_threads() -> usize {
        1
    }

    pub(crate) trait InTurn: IntoIterator + Sized {
        fn into_par_iter(self) -> Self::IntoIter {
            self.into_iter()
        }
    }

    impl<I: IntoIterator> InTurn for I {}

    pub(crate) trait SliceInTurn<T> {
        fn par_iter(&self) -> std::slice::Iter<'_, T>;
    }

    impl<T> SliceInTurn<T> for [T] {
        fn par_iter(&self) -> std::slice::Iter<'_, T> {
            self.iter()
        }
    }

    pub(crate) trait EachInTurn: Iterator + Sized {
        fn with_min_len(self, _: usize) -> Self {
            self
        }

        fn map_init<T, R>(
            self,
            init: impl FnOnce() -> T,
            mut each: impl FnMut(&mut T, Self::Item) -> R,
        ) -> impl Iterator<Item = R> {
            let mut state = init();
            self.map(move |item| each(&mut state, item))
        }
    }

    impl<I: Iterator> EachInTurn for I {}
}
