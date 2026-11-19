//! O que um tipo lê de uma chave das settings: os campos de uma struct ou as variantes de um enum,
//! como o derive do serde os declara. Serve à conferência, nos builds de debug, de que o código só
//! lê o que o schema descreve.

use std::fmt;

use serde::de::{self, DeserializeOwned, Deserializer, Visitor};

/// Os nomes que um tipo lê logo abaixo da chave.
#[derive(Debug, Default)]
pub struct Shape {
    /// Os campos de uma struct.
    pub fields: &'static [&'static str],
    /// As variantes de um enum.
    pub variants: &'static [&'static str],
}

/// A forma de `T`: vazia num tipo que não é struct nem enum, como um número ou um mapa.
pub fn of<T: DeserializeOwned>() -> Shape {
    let mut shape = Shape::default();
    // O probe sempre recusa o valor: só interessa o que o tipo pediu antes disso.
    let _ = T::deserialize(Probe { shape: &mut shape });
    shape
}

/// Um deserializer que anota a struct ou o enum que o tipo pede e para aí.
struct Probe<'a> {
    shape: &'a mut Shape,
}

#[derive(Debug)]
struct Stop;

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("shape probed")
    }
}

impl std::error::Error for Stop {}

impl de::Error for Stop {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self
    }
}

impl<'de> Deserializer<'de> for Probe<'_> {
    type Error = Stop;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Stop> {
        Err(Stop)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Stop> {
        self.shape.fields = fields;
        Err(Stop)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        variants: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Stop> {
        self.shape.variants = variants;
        Err(Stop)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct newtype_struct seq tuple tuple_struct map identifier ignored_any
    }
}
