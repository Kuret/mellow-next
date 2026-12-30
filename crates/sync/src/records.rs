//! Device-only records use the enclosing journal transaction when provided.
//! The numeric slot and device binding are authenticated separately from commands.
use crate::{Binding, Key};
use anyhow::{Context, Result, ensure};
use mellow_wire::VERSION;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

pub(super) struct LocalRecords<'a> {
    pub db: &'a Connection,
    pub binding: Binding,
    pub key: &'a Key,
}

impl LocalRecords<'_> {
    pub fn read<T: DeserializeOwned + Default>(&self, slot: u32) -> Result<T> {
        let sealed: Option<String> = self
            .db
            .query_row(
                "SELECT sealed FROM local_state WHERE slot=?",
                [slot],
                |row| row.get(0),
            )
            .optional()?;
        match sealed {
            Some(data) => self.key.open(("local", VERSION, self.binding, slot), &data),
            None => Ok(T::default()),
        }
    }

    pub fn seal(&self, slot: u32, value: &impl Serialize) -> Result<String> {
        self.try_seal(slot, value)?
            .context("Local record too large.")
    }

    pub fn try_seal(&self, slot: u32, value: &impl Serialize) -> Result<Option<String>> {
        let sealed = self
            .key
            .seal(("local", VERSION, self.binding, slot), value)?;
        Ok((sealed.len() <= 8 * 1024 * 1024).then_some(sealed))
    }

    pub fn write(&self, slot: u32, value: &impl Serialize) -> Result<()> {
        Self::write_sealed(self.db, slot, &self.seal(slot, value)?)
    }

    pub fn write_sealed(db: &Connection, slot: u32, sealed: &str) -> Result<()> {
        ensure!(
            db.execute(
                "INSERT OR REPLACE INTO local_state(slot,sealed) VALUES(?,?)",
                params![slot, sealed],
            )? == 1,
            "Local record was not saved."
        );
        Ok(())
    }
}
