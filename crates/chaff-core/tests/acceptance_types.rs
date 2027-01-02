//! Milestone 1 Acceptance & Edge-Case Tests (`REQ-TYPE-001..005`).

use std::fmt;
use std::path::PathBuf;

use chaff_core::{
    ActionKind, ActionPlan, CameraExif, ChaffConfig, ChaffError, ClutterKind, ConfidenceScore,
    Disposition, ExecutionMode, ExecutionReport, FolderOrigin, MediaId, MediaItem, PerceptualHash,
    PlannedAction, ProtectionLock, UndoEntry, UndoManifest,
};
use image::{Rgb, RgbImage};
use serde::de::{
    self, DeserializeOwned, EnumAccess, IntoDeserializer, MapAccess, SeqAccess, VariantAccess,
    Visitor,
};
use serde::ser::{
    self, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant, SerializeTuple,
    SerializeTupleStruct, SerializeTupleVariant,
};
use serde::{Deserialize, Serialize};

/// Procedurally generates a deterministic synthetic checkerboard RGB image (`ACCEPTANCE_TESTS.md`).
fn synth_checkerboard(w: u32, h: u32, cell_px: u32, lo: u8, hi: u8) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let is_hi = ((x / cell_px) + (y / cell_px)).is_multiple_of(2);
            let v = if is_hi { hi } else { lo };
            img.put_pixel(x, y, Rgb([v, v, v]));
        }
    }
    img
}

/// Procedurally generates a deterministic pocket-dark synthetic RGB image (`ACCEPTANCE_TESTS.md`).
fn synth_pocket_dark(w: u32, h: u32) -> RgbImage {
    let mut state: u32 = 0xC0FF_EE01;
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = 2 + ((state >> 24) as u8 % 10);
            img.put_pixel(x, y, Rgb([v, v, v]));
        }
    }
    img
}

fn build_synthetic_media_item(
    path_str: &str,
    img: &RgbImage,
    exif: Option<CameraExif>,
    perceptual_hash: PerceptualHash,
) -> MediaItem {
    let path = PathBuf::from(path_str);
    let raw = img.as_raw();
    let byte_size = raw.len() as u64;
    let blake3_hash = *blake3::hash(raw).as_bytes();
    let origin = FolderOrigin::from_path(&path);
    let id = MediaId::from_path_and_size(&path, byte_size);
    MediaItem::new(
        id,
        path,
        byte_size,
        1_798_500_000,
        img.dimensions(),
        origin,
        exif,
        blake3_hash,
        perceptual_hash,
    )
}

// ---------------------------------------------------------------------------
// Minimal pure-Rust in-memory Serde value round-tripper (zero extra crates)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum SerdeVal {
    Unit,
    Bool(bool),
    U64(u64),
    I64(i64),
    F64(f64),
    Str(String),
    Option(Option<Box<SerdeVal>>),
    Seq(Vec<SerdeVal>),
    Map(Vec<(SerdeVal, SerdeVal)>),
    Enum(String, Box<SerdeVal>),
}

#[derive(Debug)]
struct ValError(String);

impl fmt::Display for ValError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ValError {}
impl ser::Error for ValError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}
impl de::Error for ValError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

struct ValSerializer;

struct SeqBuilder(Vec<SerdeVal>);
struct EnumSeqBuilder(String, Vec<SerdeVal>);
struct MapBuilder {
    entries: Vec<(SerdeVal, SerdeVal)>,
    next_key: Option<SerdeVal>,
}
struct EnumMapBuilder(String, Vec<(SerdeVal, SerdeVal)>);

impl ser::Serializer for ValSerializer {
    type Ok = SerdeVal;
    type Error = ValError;
    type SerializeSeq = SeqBuilder;
    type SerializeTuple = SeqBuilder;
    type SerializeTupleStruct = SeqBuilder;
    type SerializeTupleVariant = EnumSeqBuilder;
    type SerializeMap = MapBuilder;
    type SerializeStruct = MapBuilder;
    type SerializeStructVariant = EnumMapBuilder;

    fn serialize_bool(self, v: bool) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Bool(v))
    }
    fn serialize_i8(self, v: i8) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::I64(i64::from(v)))
    }
    fn serialize_i16(self, v: i16) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::I64(i64::from(v)))
    }
    fn serialize_i32(self, v: i32) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::I64(i64::from(v)))
    }
    fn serialize_i64(self, v: i64) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::I64(v))
    }
    fn serialize_u8(self, v: u8) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::U64(u64::from(v)))
    }
    fn serialize_u16(self, v: u16) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::U64(u64::from(v)))
    }
    fn serialize_u32(self, v: u32) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::U64(u64::from(v)))
    }
    fn serialize_u64(self, v: u64) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::U64(v))
    }
    fn serialize_f32(self, v: f32) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::F64(f64::from(v)))
    }
    fn serialize_f64(self, v: f64) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::F64(v))
    }
    fn serialize_char(self, v: char) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Str(v.to_string()))
    }
    fn serialize_str(self, v: &str) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Str(v.to_owned()))
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Seq(
            v.iter().map(|b| SerdeVal::U64(u64::from(*b))).collect(),
        ))
    }
    fn serialize_none(self) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Option(None))
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Option(Some(Box::new(
            value.serialize(ValSerializer)?,
        ))))
    }
    fn serialize_unit(self) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Unit)
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Unit)
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Enum(variant.to_owned(), Box::new(SerdeVal::Unit)))
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<SerdeVal, ValError> {
        value.serialize(ValSerializer)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Enum(
            variant.to_owned(),
            Box::new(value.serialize(ValSerializer)?),
        ))
    }
    fn serialize_seq(self, _len: Option<usize>) -> Result<SeqBuilder, ValError> {
        Ok(SeqBuilder(Vec::new()))
    }
    fn serialize_tuple(self, _len: usize) -> Result<SeqBuilder, ValError> {
        Ok(SeqBuilder(Vec::new()))
    }
    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<SeqBuilder, ValError> {
        Ok(SeqBuilder(Vec::new()))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<EnumSeqBuilder, ValError> {
        Ok(EnumSeqBuilder(variant.to_owned(), Vec::new()))
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<MapBuilder, ValError> {
        Ok(MapBuilder {
            entries: Vec::new(),
            next_key: None,
        })
    }
    fn serialize_struct(self, _name: &'static str, _len: usize) -> Result<MapBuilder, ValError> {
        Ok(MapBuilder {
            entries: Vec::new(),
            next_key: None,
        })
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<EnumMapBuilder, ValError> {
        Ok(EnumMapBuilder(variant.to_owned(), Vec::new()))
    }
}

impl SerializeSeq for SeqBuilder {
    type Ok = SerdeVal;
    type Error = ValError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), ValError> {
        self.0.push(value.serialize(ValSerializer)?);
        Ok(())
    }
    fn end(self) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Seq(self.0))
    }
}
impl SerializeTuple for SeqBuilder {
    type Ok = SerdeVal;
    type Error = ValError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), ValError> {
        self.0.push(value.serialize(ValSerializer)?);
        Ok(())
    }
    fn end(self) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Seq(self.0))
    }
}
impl SerializeTupleStruct for SeqBuilder {
    type Ok = SerdeVal;
    type Error = ValError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), ValError> {
        self.0.push(value.serialize(ValSerializer)?);
        Ok(())
    }
    fn end(self) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Seq(self.0))
    }
}
impl SerializeTupleVariant for EnumSeqBuilder {
    type Ok = SerdeVal;
    type Error = ValError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), ValError> {
        self.1.push(value.serialize(ValSerializer)?);
        Ok(())
    }
    fn end(self) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Enum(self.0, Box::new(SerdeVal::Seq(self.1))))
    }
}
impl SerializeMap for MapBuilder {
    type Ok = SerdeVal;
    type Error = ValError;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), ValError> {
        self.next_key = Some(key.serialize(ValSerializer)?);
        Ok(())
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), ValError> {
        let k = self
            .next_key
            .take()
            .ok_or_else(|| ValError("missing map key".into()))?;
        self.entries.push((k, value.serialize(ValSerializer)?));
        Ok(())
    }
    fn end(self) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Map(self.entries))
    }
}
impl SerializeStruct for MapBuilder {
    type Ok = SerdeVal;
    type Error = ValError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), ValError> {
        self.entries
            .push((SerdeVal::Str(key.to_owned()), value.serialize(ValSerializer)?));
        Ok(())
    }
    fn end(self) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Map(self.entries))
    }
}
impl SerializeStructVariant for EnumMapBuilder {
    type Ok = SerdeVal;
    type Error = ValError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), ValError> {
        self.1
            .push((SerdeVal::Str(key.to_owned()), value.serialize(ValSerializer)?));
        Ok(())
    }
    fn end(self) -> Result<SerdeVal, ValError> {
        Ok(SerdeVal::Enum(self.0, Box::new(SerdeVal::Map(self.1))))
    }
}

impl<'de> de::Deserializer<'de> for SerdeVal {
    type Error = ValError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ValError> {
        match self {
            SerdeVal::Unit => visitor.visit_unit(),
            SerdeVal::Bool(v) => visitor.visit_bool(v),
            SerdeVal::U64(v) => visitor.visit_u64(v),
            SerdeVal::I64(v) => visitor.visit_i64(v),
            SerdeVal::F64(v) => visitor.visit_f64(v),
            SerdeVal::Str(v) => visitor.visit_string(v),
            SerdeVal::Option(None) => visitor.visit_none(),
            SerdeVal::Option(Some(inner)) => visitor.visit_some(*inner),
            SerdeVal::Seq(items) => visitor.visit_seq(ValSeqAccess(items.into_iter())),
            SerdeVal::Map(entries) => visitor.visit_map(ValMapAccess {
                iter: entries.into_iter(),
                pending_val: None,
            }),
            SerdeVal::Enum(variant, payload) => visitor.visit_enum(ValEnumAccess(variant, *payload)),
        }
    }

    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ValError> {
        match self {
            SerdeVal::U64(v) => {
                let b = u8::try_from(v).map_err(|_| ValError(format!("u8 out of range: {v}")))?;
                visitor.visit_u8(b)
            }
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ValError> {
        match self {
            SerdeVal::U64(v) => {
                let n = u16::try_from(v).map_err(|_| ValError(format!("u16 out of range: {v}")))?;
                visitor.visit_u16(n)
            }
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ValError> {
        match self {
            SerdeVal::U64(v) => {
                let n = u32::try_from(v).map_err(|_| ValError(format!("u32 out of range: {v}")))?;
                visitor.visit_u32(n)
            }
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ValError> {
        match self {
            SerdeVal::F64(v) => visitor.visit_f32(v as f32),
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, ValError> {
        visitor.visit_newtype_struct(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u64 f64 char str string bytes byte_buf option unit
        unit_struct seq tuple tuple_struct map struct enum identifier ignored_any
    }
}

struct ValSeqAccess(std::vec::IntoIter<SerdeVal>);
impl<'de> SeqAccess<'de> for ValSeqAccess {
    type Error = ValError;
    fn next_element_seed<T: de::DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, ValError> {
        match self.0.next() {
            Some(v) => seed.deserialize(v).map(Some),
            None => Ok(None),
        }
    }
}

struct ValMapAccess {
    iter: std::vec::IntoIter<(SerdeVal, SerdeVal)>,
    pending_val: Option<SerdeVal>,
}
impl<'de> MapAccess<'de> for ValMapAccess {
    type Error = ValError;
    fn next_key_seed<K: de::DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, ValError> {
        match self.iter.next() {
            Some((k, v)) => {
                self.pending_val = Some(v);
                seed.deserialize(k).map(Some)
            }
            None => Ok(None),
        }
    }
    fn next_value_seed<V: de::DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, ValError> {
        let v = self
            .pending_val
            .take()
            .ok_or_else(|| ValError("missing pending map value".into()))?;
        seed.deserialize(v)
    }
}

struct ValEnumAccess(String, SerdeVal);
impl<'de> EnumAccess<'de> for ValEnumAccess {
    type Error = ValError;
    type Variant = SerdeVal;
    fn variant_seed<V: de::DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), ValError> {
        let val = seed.deserialize(SerdeVal::Str(self.0))?;
        Ok((val, self.1))
    }
}
impl<'de> VariantAccess<'de> for SerdeVal {
    type Error = ValError;
    fn unit_variant(self) -> Result<(), ValError> {
        match self {
            SerdeVal::Unit => Ok(()),
            other => Err(ValError(format!("expected unit variant, got {other:?}"))),
        }
    }
    fn newtype_variant_seed<T: de::DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> Result<T::Value, ValError> {
        seed.deserialize(self)
    }
    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, ValError> {
        de::Deserializer::deserialize_any(self, visitor)
    }
    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, ValError> {
        de::Deserializer::deserialize_any(self, visitor)
    }
}

fn serde_roundtrip<T: Serialize + DeserializeOwned>(value: &T) -> T {
    let encoded = value.serialize(ValSerializer).expect("serialize failed");
    T::deserialize(encoded).expect("deserialize failed")
}

// ===========================================================================
// Milestone 1 Acceptance Tests (1-to-1 with specs/ACCEPTANCE_TESTS.md)
// ===========================================================================

/// REQ-TYPE-001: MediaId, MediaItem, FolderOrigin classification/priority, and CameraExif round-trip.
#[test]
fn req_type_001_media_item_folder_origin_and_camera_exif_roundtrip() {
    let camera_frame = synth_checkerboard(64, 48, 8, 20, 220);
    let camera_exif = CameraExif {
        make: Some("Google".to_owned()),
        model: Some("Pixel 9".to_owned()),
        captured_at_unix_secs: Some(1_798_500_000),
        exposure_time_num_den: Some((1, 125)),
        f_number_tenths: Some(17),
        iso: Some(100),
        flash_fired: Some(false),
        orientation: Some(1),
    };
    let camera_item = build_synthetic_media_item(
        "DCIM/Camera/IMG_001.jpg",
        &camera_frame,
        Some(camera_exif),
        PerceptualHash::new(0xAAAA_5555_AAAA_5555, 0x1234_5678_9ABC_DEF0),
    );

    let stripped_exif = CameraExif::default();
    let wa_item = build_synthetic_media_item(
        "WhatsApp Images/IMG-WA0001.jpg",
        &camera_frame,
        Some(stripped_exif),
        PerceptualHash::new(0xAAAA_5555_AAAA_5555, 0x1234_5678_9ABC_DEF0),
    );

    assert_eq!(camera_item.origin, FolderOrigin::Camera);
    assert_eq!(wa_item.origin, FolderOrigin::WhatsApp);
    assert!(
        camera_item.origin.survivorship_rank() > wa_item.origin.survivorship_rank(),
        "Camera origin must outrank WhatsApp origin"
    );
    assert!(!camera_item.origin.is_messaging_or_downloads());
    assert!(wa_item.origin.is_messaging_or_downloads());

    assert!(
        camera_item
            .exif
            .as_ref()
            .expect("camera exif")
            .has_optical_signature()
    );
    assert!(
        !wa_item
            .exif
            .as_ref()
            .expect("stripped exif")
            .has_optical_signature()
    );

    // Additional origins
    assert_eq!(
        FolderOrigin::from_path(&PathBuf::from("DCIM/Screenshots/Screenshot_20261229.png")),
        FolderOrigin::Screenshots
    );
    assert_eq!(
        FolderOrigin::from_path(&PathBuf::from("Telegram/Telegram Images/photo.jpg")),
        FolderOrigin::Telegram
    );
    assert_eq!(
        FolderOrigin::from_path(&PathBuf::from("Downloads/archive_meme.webp")),
        FolderOrigin::Downloads
    );

    // Serde roundtrip
    let rt_camera = serde_roundtrip(&camera_item);
    assert_eq!(rt_camera, camera_item);
}

/// REQ-TYPE-002: Bounded ConfidenceScore(0..=100) enforcement across try_new, clamping, and serde.
#[test]
fn req_type_002_confidence_score_enforces_0_to_100_bounds() {
    // Derive synthetic dark-frame metric (mean luma -> dark confidence in 0..=100)
    let dark_img = synth_pocket_dark(64, 64);
    let mean_luma = dark_img.pixels().map(|p| u64::from(p.0[0])).sum::<u64>() / (64 * 64);
    let live_score = ConfidenceScore::new((100u64.saturating_sub(mean_luma)) as u8);
    assert!(live_score.get() <= 100 && live_score.get() >= 85);

    assert_eq!(ConfidenceScore::try_new(0).unwrap().get(), 0);
    assert_eq!(ConfidenceScore::try_new(100).unwrap().get(), 100);
    assert!(matches!(
        ConfidenceScore::try_new(101),
        Err(ChaffError::InvalidConfidenceScore(101))
    ));
    assert!(matches!(
        ConfidenceScore::try_new(255),
        Err(ChaffError::InvalidConfidenceScore(255))
    ));

    // Deserialization must reject > 100
    let ok_de: Result<ConfidenceScore, de::value::Error> =
        ConfidenceScore::deserialize(88u8.into_deserializer());
    assert_eq!(ok_de.unwrap().get(), 88);

    let err_de: Result<ConfidenceScore, de::value::Error> =
        ConfidenceScore::deserialize(101u8.into_deserializer());
    assert!(err_de.is_err(), "deserializing 101 must fail");
}

/// REQ-TYPE-003: 64-bit PerceptualHash (dHash + pHash) constant-time Hamming distance.
#[test]
fn req_type_003_perceptual_hash_64bit_dhash_phash_hamming() {
    // Derive two 64-bit signatures from 8x8 synthetic images + controlled bit perturbations
    let img_a = synth_checkerboard(8, 8, 2, 10, 240);
    let mut bits_a: u64 = 0;
    for (idx, px) in img_a.pixels().enumerate() {
        if px.0[0] > 127 {
            bits_a |= 1u64 << idx;
        }
    }

    let hash_a = PerceptualHash::new(bits_a, 0xF0F0_F0F0_0F0F_0F0F);
    // Flip 3 bits in dhash and 5 bits in phash to model minor JPEG recompression
    let hash_b = PerceptualHash::new(bits_a ^ 0b1011, 0xF0F0_F0F0_0F0F_0F0F ^ 0b1_1101);
    // Inverted checkerboard pattern (all 64 bits inverted)
    let hash_c = PerceptualHash::new(!bits_a, !0xF0F0_F0F0_0F0F_0F0Fu64);

    assert_eq!(hash_a.dhash_distance(&hash_b), 3);
    assert_eq!(hash_a.phash_distance(&hash_b), 4);
    assert!(hash_a.dhash_distance(&hash_b) <= 4);
    assert!(hash_a.phash_distance(&hash_b) <= 6);
    assert_eq!(hash_a.dhash_distance(&hash_c), 64);
    assert!(hash_a.dhash_distance(&hash_c) >= 24);
    assert_eq!(hash_a.combined_distance(&hash_b), 7);
}

/// REQ-TYPE-004: ProtectionLock safety invariant blocks AutoTrash and AutoPurge at the API boundary.
#[test]
fn req_type_004_protection_lock_blocks_destructive_planning() {
    let dark_img = synth_pocket_dark(32, 32);
    let locks = [
        ProtectionLock::FaceShieldProtected,
        ProtectionLock::UserPinned,
        ProtectionLock::CameraOriginalProtected,
        ProtectionLock::BurstWinner,
    ];

    let mut plan = ActionPlan::new("run-20261229-type004", 1_798_500_100).unwrap();

    for (i, lock) in locks.into_iter().enumerate() {
        let item = build_synthetic_media_item(
            &format!("WhatsApp Images/locked_{i}.png"),
            &dark_img,
            None,
            PerceptualHash::new(i as u64, i as u64),
        )
        .with_protection_lock(lock);

        assert!(item.is_protected());
        assert!(item.has_protection_lock(lock));

        // Direct construction and direct plan insertion MUST hard-reject AutoTrash & AutoPurge
        for destructive_kind in [ActionKind::AutoTrash, ActionKind::AutoPurge] {
            let action_res = PlannedAction::try_new(
                &item,
                destructive_kind,
                ClutterKind::PocketDark,
                ConfidenceScore::new(95),
                item.byte_size,
            );
            assert!(matches!(
                action_res,
                Err(ChaffError::ProtectedItemViolation { .. })
            ));

            let add_res = plan.try_add_action(
                &item,
                destructive_kind,
                ClutterKind::PocketDark,
                ConfidenceScore::new(95),
                item.byte_size,
            );
            assert!(matches!(
                add_res,
                Err(ChaffError::ProtectedItemViolation { .. })
            ));
        }

        // Candidate evaluation must block destructive dispositions and record protected_skipped
        let verdict = plan
            .evaluate_candidate(
                &item,
                Disposition::AutoTrash,
                ClutterKind::Meme,
                ConfidenceScore::new(99),
                item.byte_size,
            )
            .unwrap();
        assert_eq!(verdict, Disposition::Keep);
    }

    assert!(
        plan.actions().is_empty(),
        "zero destructive actions may be scheduled for protected items"
    );
    assert_eq!(plan.protected_skipped(), 4);
    assert_eq!(plan.total_estimated_bytes_saved(), 0);
}

/// REQ-TYPE-005: ActionPlan, ExecutionReport, and UndoManifest serde round-trip & invariants.
#[test]
fn req_type_005_action_plan_execution_report_undo_manifest_serde() {
    let synth_img = synth_checkerboard(32, 32, 4, 30, 230);
    let wa_dup = build_synthetic_media_item(
        "WhatsApp Images/dup_01.webp",
        &synth_img,
        None,
        PerceptualHash::new(0x1111, 0x2222),
    );
    let keeper_heavy = build_synthetic_media_item(
        "DCIM/Camera/keeper_heavy.webp",
        &synth_img,
        None,
        PerceptualHash::new(0x3333, 0x4444),
    )
    .with_protection_lock(ProtectionLock::CameraOriginalProtected);

    let mut plan = ActionPlan::new("run-20261229-type005", 1_798_500_200).unwrap();
    plan.try_add_action(
        &wa_dup,
        ActionKind::AutoTrash,
        ClutterKind::ExactDuplicate,
        ConfidenceScore::MAX,
        wa_dup.byte_size,
    )
    .unwrap();
    // Non-destructive GhostDiet compaction is permitted on a keeper
    plan.try_add_action(
        &keeper_heavy,
        ActionKind::GhostDiet,
        ClutterKind::OversizedKeeper,
        ConfidenceScore::new(85),
        1_024,
    )
    .unwrap();

    let report = ExecutionReport {
        run_id: plan.run_id().to_owned(),
        mode: ExecutionMode::StageToTrash,
        trashed_count: 1,
        purged_count: 0,
        shrunk_count: 1,
        skipped_count: 0,
        bytes_reclaimed: wa_dup.byte_size + 1_024,
        manifest_path: Some(PathBuf::from(
            ".chaff-trash/run-20261229-type005/manifest.json",
        )),
    };

    let manifest = UndoManifest {
        run_id: plan.run_id().to_owned(),
        created_at_unix_secs: 1_798_500_205,
        entries: vec![UndoEntry {
            media_id: wa_dup.id,
            staged_relative_path: PathBuf::from("0_dup_01.webp"),
            original_path: wa_dup.path.clone(),
            blake3_hash: wa_dup.blake3_hash,
            byte_size: wa_dup.byte_size,
            modified_at_unix_secs: wa_dup.modified_at_unix_secs,
        }],
    };

    assert_eq!(serde_roundtrip(&plan), plan);
    assert_eq!(serde_roundtrip(&report), report);
    assert_eq!(serde_roundtrip(&manifest), manifest);
}

// ===========================================================================
// Edge-Case Tests
// ===========================================================================

#[test]
fn edge_confidence_score_clamping_bounds() {
    assert_eq!(ConfidenceScore::new(0).get(), 0);
    assert_eq!(ConfidenceScore::new(50).get(), 50);
    assert_eq!(ConfidenceScore::new(100).get(), 100);
    assert_eq!(ConfidenceScore::new(101).get(), 100);
    assert_eq!(ConfidenceScore::new(255).get(), 100);
    assert_eq!(ConfidenceScore::clamped(180), ConfidenceScore::MAX);
    assert_eq!(ConfidenceScore::default(), ConfidenceScore::ZERO);
}

#[test]
fn edge_perceptual_hash_hamming_symmetry_and_0_to_64_extremes() {
    let zero = PerceptualHash::new(0, 0);
    let max = PerceptualHash::new(u64::MAX, u64::MAX);
    let mid = PerceptualHash::new(0x0F0F_0F0F_0F0F_0F0F, 0xAAAA_AAAA_AAAA_AAAA);

    assert_eq!(zero.dhash_distance(&zero), 0);
    assert_eq!(max.phash_distance(&max), 0);
    assert_eq!(zero.dhash_distance(&max), 64);
    assert_eq!(max.dhash_distance(&zero), 64);
    assert_eq!(zero.phash_distance(&max), 64);
    assert_eq!(zero.combined_distance(&max), 128);

    // Symmetry & triangle inequality
    assert_eq!(mid.dhash_distance(&max), max.dhash_distance(&mid));
    assert_eq!(mid.phash_distance(&zero), zero.phash_distance(&mid));
    assert!(
        zero.dhash_distance(&max) <= zero.dhash_distance(&mid) + mid.dhash_distance(&max),
        "Hamming distance must satisfy triangle inequality"
    );
}

#[test]
fn edge_action_plan_reclaimable_byte_totals_and_validation() {
    assert!(matches!(
        ActionPlan::new("   ", 100),
        Err(ChaffError::InvalidRunId)
    ));

    let img = synth_checkerboard(16, 16, 4, 0, 255); // 16 * 16 * 3 = 768 bytes
    let item_a = build_synthetic_media_item(
        "Downloads/a.jpg",
        &img,
        None,
        PerceptualHash::new(1, 1),
    );
    let item_b = build_synthetic_media_item(
        "Telegram/b.jpg",
        &img,
        None,
        PerceptualHash::new(2, 2),
    );
    let item_c = build_synthetic_media_item(
        "DCIM/Camera/c.jpg",
        &img,
        None,
        PerceptualHash::new(3, 3),
    );

    let mut plan = ActionPlan::new("run-totals", 1_800_000_000).unwrap();

    // Even if caller passes an inflated savings estimate, AutoTrash reclaims exact item.byte_size
    plan.try_add_action(
        &item_a,
        ActionKind::AutoTrash,
        ClutterKind::Meme,
        ConfidenceScore::new(90),
        999_999,
    )
    .unwrap();
    assert_eq!(plan.total_estimated_bytes_saved(), item_a.byte_size);

    // Duplicate action for the same MediaId must be rejected without mutating totals
    let dup_err = plan.try_add_action(
        &item_a,
        ActionKind::AutoPurge,
        ClutterKind::Meme,
        ConfidenceScore::new(90),
        item_a.byte_size,
    );
    assert!(matches!(dup_err, Err(ChaffError::DuplicateMediaAction(id)) if id == item_a.id));
    assert_eq!(plan.total_estimated_bytes_saved(), item_a.byte_size);

    // AutoPurge adds exact byte_size; GhostDiet clamps savings to <= item_c.byte_size
    plan.try_add_action(
        &item_b,
        ActionKind::AutoPurge,
        ClutterKind::Meme,
        ConfidenceScore::new(95),
        0,
    )
    .unwrap();
    plan.try_add_action(
        &item_c,
        ActionKind::GhostDiet,
        ClutterKind::OversizedKeeper,
        ConfidenceScore::new(80),
        300,
    )
    .unwrap();

    assert_eq!(
        plan.total_estimated_bytes_saved(),
        item_a.byte_size + item_b.byte_size + 300
    );
    assert_eq!(plan.actions().len(), 3);
}

#[test]
fn edge_chaff_config_defaults_match_spec() {
    let cfg = ChaffConfig::default();
    assert_eq!(cfg.preview_max_edge, 256);
    assert_eq!(cfg.near_dup_max_dhash_distance, 3);
    assert_eq!(cfg.near_dup_max_phash_distance, 4);
    assert!((cfg.near_dup_max_aspect_delta - 0.04).abs() < 1e-6);
    assert!((cfg.near_dup_max_luma_delta - 12.0).abs() < 1e-6);
    assert_eq!(cfg.burst_window_secs, 8);
    assert_eq!(cfg.burst_max_span_secs, 30);
    assert_eq!(cfg.burst_max_dhash_distance, 10);
    assert_eq!(cfg.burst_max_phash_distance, 10);
    assert_eq!(cfg.screenshot_ttl_secs, 86_400);
    assert_eq!(cfg.meme_score_threshold.get(), 70);
    assert_eq!(cfg.face_shield_min_confidence.get(), 60);
    assert!(!cfg.meme_auto_purge);
    assert_eq!(cfg.ghost_diet_min_savings_pct, 25);
    assert_eq!(cfg.default_execution_mode, ExecutionMode::StageToTrash);
}
