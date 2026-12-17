//! Deterministic, finite, no external data. A worker checks a digest at each
//! chunk boundary, including partial-duration stages. Change the offline known
//! answers only when the corresponding input or transformation changes.
//!
//! The four transaction answers per workload were calculated outside this crate for
//! seeds 0..3 with an independent bit-at-a-time ECMA polynomial oracle.
//! The references used raw dictionary bytes, recursive expression walks,
//! direct matrix products, graph indegrees and an exclusive-upper-bound
//! arithmetic coder. No warm-up result or other worker supplies a baseline.
mod boost;
mod checksum;
mod setup;
use checksum::{Digest, Sequence};
mod build;
mod coding;
mod jit;
#[cfg(test)]
mod tests;
mod video;

use diag_model::WorkloadKind;
use std::{hint::black_box, sync::atomic::AtomicU64};

enum Task {
    Sweep,
    Setup(Option<Box<setup::Deployment>>),
    Shader(coding::Stream),
    Archive(coding::Stream),
    Build(build::Sources),
    Video,
    Jit(Box<jit::Scripts>),
}

pub(crate) struct Kernels {
    task: Task,
    #[cfg(test)]
    flip: bool,
}

impl Kernels {
    pub(crate) fn new(kind: WorkloadKind) -> Self {
        use WorkloadKind::*;
        let task = match kind {
            PerCoreBoostSweep => Task::Sweep,
            WindowsSetupSimulation => Task::Setup(setup::Deployment::new().map(Box::new)),
            ShaderWarmup => Task::Shader(coding::Stream::new(1024)),
            ArchiveDecompression => Task::Archive(coding::Stream::new(4096)),
            ParallelBuild => Task::Build(build::Sources::new()),
            HybridVideoEncode => Task::Video,
            JitTlsBurst => Task::Jit(Box::new(jit::Scripts::new())),
        };
        Self {
            task,
            #[cfg(test)]
            flip: false,
        }
    }

    pub(crate) fn available(&self) -> bool {
        match &self.task {
            Task::Jit(scripts) => scripts.available(),
            Task::Setup(worker) => worker.is_some(),
            _ => true,
        }
    }

    #[cfg(test)]
    pub(crate) fn inject_bit_flip(&mut self) {
        self.flip = true;
    }

    #[cfg(test)]
    pub(crate) fn flip_setup_payload(&mut self, iteration: u64) {
        let Task::Setup(Some(setup)) = &mut self.task else {
            panic!("setup fixture not initialized")
        };
        setup.flip_payload(iteration);
    }

    /// A zero digest is reserved for structural errors (invalid stream, AST,
    /// symbol collision, etc). None of the independent reference CRCs is zero.
    #[inline(never)]
    pub(crate) fn verify(
        &mut self,
        iteration: u64,
        symbols: &[AtomicU64],
    ) -> Result<(), (u64, u64)> {
        let index = black_box(iteration as usize & 3);
        let (reference, observed) = match &mut self.task {
            Task::Sweep => (boost::EXPECTED[index], Some(boost::run(index, true))),
            Task::Setup(worker) => worker
                .as_mut()
                .ok_or((1, 0))?
                .checked(black_box(iteration))?,
            Task::Shader(stream) => (coding::SHADER[index], stream.shader(index)),
            Task::Archive(stream) => (coding::ARCHIVE[index], stream.archive(index)),
            Task::Build(sources) => (build::EXPECTED[index], sources.compile(index, symbols)),
            Task::Video => (video::EXPECTED[index], Some(video::run(index, true))),
            Task::Jit(scripts) => (jit::EXPECTED[index], scripts.interpret(index)),
        };
        let actual = black_box(observed.unwrap_or(0));
        #[cfg(test)]
        let actual = actual ^ u64::from(std::mem::take(&mut self.flip));
        let expected = black_box(reference);
        if actual == expected {
            Ok(())
        } else {
            Err((expected, actual))
        }
    }
}
