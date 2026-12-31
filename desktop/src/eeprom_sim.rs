//! In-memory EEPROM peer. Exercises the production RPC registry, lease and
//! transfer path without opening a serial port or writing user configuration.
use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Blank,
    Occupied,
    WrongAddress,
    VerifyMismatch,
    RejectEnd,
    SignedHex,
}

#[test]
fn simulated_controller_commits_only_verified_blank_images() {
    for (index, case) in [
        Case::Blank,
        Case::Occupied,
        Case::WrongAddress,
        Case::VerifyMismatch,
        Case::RejectEnd,
        Case::SignedHex,
    ]
    .into_iter()
    .enumerate()
    {
        let uid = format!("SIMULATED-{index}");
        let id = 700 + index as u64;
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        opened(&uid, id, tx);
        registry()
            .lock()
            .unwrap()
            .links
            .get_mut(&uid)
            .unwrap()
            .eeprom_info = Some(("0x50".into(), 0, 1024, 0, None));
        let selected = selection(&uid).unwrap();
        let worker_uid = uid.clone();
        let worker = std::thread::spawn(move || {
            struct Session(String, u64);
            impl Drop for Session {
                fn drop(&mut self) {
                    closed(&self.0, self.1);
                }
            }
            let session = Session(worker_uid, id);
            eeprom_transfer_inner(&session.0, EepromOperation::Initialize, selected, |_| {})
        });
        let mut memory = [0xff; 1024];
        if case == Case::Occupied {
            memory[1023] = 0x42;
        }
        let mut writes = Vec::new();
        let mut locked = false;
        let mut ended = false;
        let mut reads = 0;
        while let Some(command) = rx.blocking_recv() {
            let fields: Vec<_> = command.split_whitespace().collect();
            assert_eq!(&fields[..2], ["ALARM", "RPC"]);
            let token = fields[2];
            let reply: String = match &fields[3..] {
                ["EINFO"] if case == Case::WrongAddress => "0x51 0 1024 0".into(),
                ["EINFO"] => "0x50 0 1024 0".into(),
                ["ELOCK"] => {
                    assert!(!locked && !ended);
                    locked = true;
                    "OK".into()
                }
                ["EREAD", _] if locked && case == Case::SignedHex => {
                    reads += 1;
                    "+0".repeat(32)
                }
                ["EREAD", addr] if locked => {
                    let offset = usize::from_str_radix(addr, 16).unwrap();
                    reads += 1;
                    if case == Case::VerifyMismatch && writes.len() == 32 && offset == 32 {
                        memory[offset] ^= 1;
                    }
                    memory[offset..offset + 32]
                        .iter()
                        .map(|b| format!("{b:02X}"))
                        .collect()
                }
                ["EWRITE", addr, hex] if locked => {
                    let offset = usize::from_str_radix(addr, 16).unwrap();
                    assert_eq!(hex.len(), 64);
                    assert!(reads >= 32);
                    for (i, byte) in memory[offset..offset + 32].iter_mut().enumerate() {
                        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap();
                    }
                    writes.push(offset);
                    if writes.len() == 1 {
                        assert_eq!(offset, 0);
                        assert_eq!(&memory[..32], &[0; 32]);
                    }
                    "OK".into()
                }
                ["EEND"] if locked => {
                    locked = false;
                    ended = true;
                    if case == Case::RejectEnd {
                        "ERR".into()
                    } else {
                        "OK".into()
                    }
                }
                _ => panic!("Unexpected request {command}"),
            };
            // An old serial worker must not satisfy this new session's request.
            assert!(response(&uid, id - 1, &format!("AR {token} ERR")));
            assert!(response(&uid, id, &format!("AR {token} {reply}")));
        }
        let result = worker.join().unwrap();
        assert!(!locked);
        assert_eq!(ended, case != Case::WrongAddress);
        assert!(selection(&uid).is_none());
        match case {
            Case::WrongAddress => {
                assert!(result.is_err());
                assert_eq!(reads, 0);
                assert!(writes.is_empty());
            }
            Case::SignedHex => {
                assert!(result.unwrap_err().contains("Invalid EEPROM"));
                assert!(writes.is_empty());
                assert_eq!(reads, 1);
            }
            Case::Occupied => {
                assert!(result.unwrap().contains("skipped"));
                assert!(writes.is_empty());
                assert_eq!(memory[1023], 0x42);
            }
            Case::VerifyMismatch => {
                assert!(result.unwrap_err().contains("verification failed"));
                assert_eq!(writes.len(), 32);
                assert_eq!(&memory[..32], &[0; 32]);
            }
            Case::Blank | Case::RejectEnd => {
                assert_eq!(writes.len(), 33);
                assert_eq!(writes.last(), Some(&0));
                assert_eq!(reads, 65);
                assert_eq!(memory[..32], expected_eeprom_header(1024).unwrap());
                assert!(memory[32..].iter().all(|b| *b == 0));
                if case == Case::Blank {
                    assert!(result.unwrap().contains("verified"));
                } else {
                    assert!(result.unwrap_err().contains("reload not confirmed"));
                }
            }
        }
    }
}
