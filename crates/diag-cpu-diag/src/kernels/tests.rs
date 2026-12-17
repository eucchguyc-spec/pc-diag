use super::*;

#[test]
fn ecma182_check_value() {
    let mut crc = Digest::default();
    crc.bytes(b"123456789");
    assert_eq!(crc.0, 0x6c40df5f0b497347);
}

#[test]
fn all_workloads_match_four_independent_answer_vectors_and_a_single_fault() {
    let symbols = std::array::from_fn::<_, 256, _>(|_| AtomicU64::new(0));
    for kind in WorkloadKind::ALL {
        let mut kernel = Kernels::new(kind);
        assert!(kernel.available());
        for i in 0..4 {
            assert_eq!(kernel.verify(i, &symbols), Ok(()), "{kind:?}/{i}");
        }
        kernel.inject_bit_flip();
        let (want, got) = kernel.verify(2, &symbols).unwrap_err();
        assert_eq!(want ^ got, 1);
        assert_eq!(kernel.verify(2, &symbols), Ok(()));
    }
}

#[test]
fn scalar_fallbacks_agree_with_native_kernels() {
    for i in 0..4 {
        assert_eq!(boost::run(i, false), boost::EXPECTED[i]);
        assert_eq!(boost::run(i, true), boost::EXPECTED[i]);
        assert_eq!(video::run(i, false), video::EXPECTED[i]);
        assert_eq!(video::run(i, true), video::EXPECTED[i]);
    }
}
