use std::{ffi::OsStr, fmt, io, io::BufReader, sync::atomic::AtomicBool};

use serde::{
    Deserialize, Deserializer,
    de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};

use super::{Probe, ProcessError, check_cancelled, process};

struct Root<'a, F, T> {
    key: &'static str,
    record: F,
    cancelled: &'a AtomicBool,
    item: std::marker::PhantomData<fn() -> T>,
}

impl<'de, T, F: FnMut(T) -> io::Result<()>> Visitor<'de> for Root<'_, F, T>
where
    T: Deserialize<'de>,
{
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "FFprobe-Objekt mit Array {}", self.key)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut found = false;
        let mut record = self.record;
        while let Some(key) = map.next_key::<String>()? {
            check_cancelled(self.cancelled).map_err(de::Error::custom)?;
            if key == self.key {
                if found {
                    return Err(de::Error::duplicate_field(self.key));
                }
                found = true;
                map.next_value_seed(Array {
                    record: &mut record,
                    cancelled: self.cancelled,
                    item: std::marker::PhantomData,
                })?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        if !found {
            return Err(de::Error::missing_field(self.key));
        }
        Ok(())
    }
}

struct Array<'a, F, T> {
    record: &'a mut F,
    cancelled: &'a AtomicBool,
    item: std::marker::PhantomData<fn() -> T>,
}

impl<'de, T, F: FnMut(T) -> io::Result<()>> DeserializeSeed<'de> for Array<'_, F, T>
where
    T: Deserialize<'de>,
{
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de, T, F: FnMut(T) -> io::Result<()>> Visitor<'de> for Array<'_, F, T>
where
    T: Deserialize<'de>,
{
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FFprobe-Array")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        loop {
            check_cancelled(self.cancelled).map_err(de::Error::custom)?;
            let Some(value) = seq.next_element::<T>()? else {
                return Ok(());
            };
            (self.record)(value).map_err(de::Error::custom)?;
        }
    }
}

impl Probe<'_> {
    pub(super) fn records<T: for<'de> Deserialize<'de>>(
        &self,
        spec: &[&str],
        key: &'static str,
        record: impl FnMut(T) -> io::Result<()> + Send,
    ) -> Result<(), ProcessError> {
        let mut args = vec![OsStr::new("-v"), OsStr::new("error")];
        args.extend(spec.iter().map(OsStr::new));
        args.extend(["-of", "json", "-i"].map(OsStr::new));
        args.push(self.source.as_os_str());
        let ((), stderr) = process::run_reader(
            self.program,
            &args,
            None,
            self.timeout,
            self.cancelled,
            |pipe| {
                let mut json = serde_json::Deserializer::from_reader(BufReader::new(pipe));
                json.deserialize_map(Root {
                    key,
                    record,
                    cancelled: self.cancelled,
                    item: std::marker::PhantomData,
                })?;
                json.end()?;
                Ok(())
            },
        )?;
        super::no_diagnostics(stderr)
    }
}
