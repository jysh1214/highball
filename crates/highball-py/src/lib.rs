//! The Python extension module, `highball._core`.
//!
//! It is deliberately tiny: one class with one method that takes a protocol
//! command as JSON text and returns the reply as JSON text. Everything
//! pleasant about the Python API lives in pure Python on top of this (see
//! `python/highball`), so the in-process transport and the HTTP transport to
//! a running server expose exactly the same commands.

use highball_core::Session;
use pyo3::prelude::*;

/// A simulator session running inside this Python process.
#[pyclass(module = "highball._core")]
struct Core {
    session: Session,
}

#[pymethods]
impl Core {
    #[new]
    fn new() -> Self {
        Core {
            session: Session::default(),
        }
    }

    /// Run one command (JSON text in, reply envelope as JSON text out).
    ///
    /// The interpreter lock is released while the simulator works, so a long
    /// `step` does not freeze other Python threads.
    fn command(&mut self, py: Python<'_>, request: &str) -> String {
        py.detach(|| self.session.execute_json(request))
    }
}

#[pymodule]
fn _core(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<Core>()?;
    module.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
