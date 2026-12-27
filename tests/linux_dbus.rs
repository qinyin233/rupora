#![cfg(target_os = "linux")]

//! Check the D-Bus adapter used by Linux accessibility with typed, in-memory headers.
//! Neither a running bus nor an accessibility session is required.
use zbus::{
    message::{Flags, Header, Type},
    zvariant::{Endian, Value, serialized::Context, to_bytes},
};

#[test]
fn dbus_header_extensions_preserve_known_values() {
    for (endian, tag) in [(Endian::Little, b'l'), (Endian::Big, b'B')] {
        let ctx = Context::new_dbus(endian, 0);
        for (field, flags) in [(false, 1_u8), (true, 1), (false, 0x81), (true, 0x81)] {
            let primary = (tag, Type::MethodCall, flags, 1_u8, 0_u32, 23_u32);
            let mut fields = vec![(2_u8, Value::from("org.example.Reader"))];
            if field {
                fields.push((42, Value::from("extension")));
            }
            fields.push((3, Value::from("Read")));
            let wire = to_bytes(ctx, &(primary, fields)).unwrap();
            let (header, consumed): (Header<'_>, _) = wire.deserialize().unwrap();
            assert_eq!(consumed, wire.len());
            assert_eq!(header.message_type(), Type::MethodCall);
            assert_eq!(header.primary().serial_num().get(), 23);
            assert_eq!(
                header.primary().flags().bits(),
                Flags::NoReplyExpected as u8
            );
            assert_eq!(header.interface().unwrap().as_str(), "org.example.Reader");
            assert_eq!(header.member().unwrap().as_str(), "Read");
        }
    }
}

#[test]
fn dbus_reserved_fields_and_invalid_known_types_are_still_rejected() {
    let ctx = Context::new_dbus(Endian::Little, 0);
    let primary = (b'l', Type::MethodCall, 0_u8, 1_u8, 0_u32, 23_u32);
    for field in [(0_u8, Value::from("reserved")), (3, Value::from(17_u32))] {
        let wire = to_bytes(ctx, &(primary, vec![field])).unwrap();
        assert!(wire.deserialize::<Header<'_>>().is_err());
    }
}
