use super::*;
use adblock::{Engine, FilterSet};
use input::{MAX_RULES, Rule, TOTAL, options, scan};
use sha2::{Digest, Sha256};
use std::{any::Any, hash::Hasher, ops::Range, sync::OnceLock};

const HEADER: usize = 80;
const MAX_FILE: usize = 256 * 1024 * 1024;
const PROBES: &str = "||blocked.mellow.invalid^$script,important\n@@||allowed.mellow.invalid^$script\ncheck.mellow.invalid##.mellow-self-check\n";

fn compatible() -> bool {
    let mut hash = rustc_hash::FxHasher::default();
    hash.write_u64(0xfedcba9876543210);
    hash.write(b"Mellow Next filter index");
    FORMAT.ends_with(&format!("{:016x}", hash.finish()))
}

pub(super) fn check_limits(sources: &[Source<'_>]) -> Result<(), CompileError> {
    let (mut bytes, mut rules) = (0, 0);
    for source in sources {
        if source.text.len() > LIST_LIMIT {
            return Err(CompileError::TooLarge(LIST_LIMIT));
        }
        bytes += source.text.len();
        if bytes > TOTAL {
            return Err(CompileError::TooLarge(TOTAL));
        }
        for line in source.text.lines().map(str::trim) {
            if !line.is_empty()
                && !line.starts_with('!')
                && !line.starts_with("[Adblock")
                && !line.starts_with("# ")
            {
                rules += 1;
                if rules > MAX_RULES {
                    return Err(CompileError::TooManyRules(MAX_RULES));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn push(out: &mut String, line: &str) {
    out.push_str(line);
    out.push('\n');
}

pub(super) struct Engines {
    pub main: Engine,
    pub stop: Engine,
    pub keep: Engine,
}

impl Engines {
    pub(super) fn build(
        target: Target,
        sources: &[Source<'_>],
        base: bool,
    ) -> Result<(Self, BTreeMap<String, Summary>), CompileError> {
        check_limits(sources)?;
        let mut main = FilterSet::new(false);
        let mut stop = FilterSet::new(false);
        let mut keep = FilterSet::new(false);
        let mut lists = BTreeMap::new();
        let mut usable = false;
        for source in sources {
            let text = conditions::expand(source.text, target).ok_or(CompileError::Directive)?;
            let mut rules = String::new();
            let mut strict = String::new();
            let mut exceptions = String::new();
            let summary = scan(&text, source.trust, |line, rule| {
                usable = true;
                match rule {
                    Rule::KeepParameters => push(&mut exceptions, line),
                    Rule::Network {
                        redirect,
                        generic_hide,
                        ..
                    } => {
                        // WebKit enforces subresource filtering in the native
                        // content lists. Only page policy and stop rules need
                        // an index in the helper.
                        match target.flavor {
                            Flavor::WebKit if !generic_hide => {}
                            Flavor::Ladybird if redirect => {
                                exports::redirect(&mut rules, line, true)
                            }
                            _ => push(&mut rules, line),
                        }
                        if source.stop {
                            push(&mut strict, line);
                        }
                    }
                    Rule::Scriptlet if target.flavor == Flavor::Ladybird => {}
                    Rule::Cosmetic { plain: false } if target.flavor == Flavor::Ladybird => {}
                    _ => push(&mut rules, line),
                }
            });
            lists.insert(source.id.to_owned(), summary);
            let opts = options(source.trust);
            main.add_filter_list(rules, opts);
            if !strict.is_empty() {
                stop.add_filter_list(strict, opts);
            }
            if !exceptions.is_empty() {
                keep.add_filter_list(exceptions, opts);
            }
        }
        if base {
            if !usable {
                return Err(CompileError::Empty);
            }
            main.add_filter_list(PROBES.into(), Default::default());
        }
        Ok((
            Self {
                main: Engine::new_with_filter_set(main),
                stop: Engine::new_with_filter_set(stop),
                keep: Engine::new_with_filter_set(keep),
            },
            lists,
        ))
    }
}

/// Pass raw lists with includes already resolved. This evaluates `!#if` for
/// `target`. Limits are 16 MiB per list, 64 MiB total and 500,000 rules.
/// The output contains no library bytes or custom overlay.
pub fn compile(target: Target, sources: &[Source<'_>]) -> Result<Compiled, CompileError> {
    std::panic::catch_unwind(|| {
        if !compatible() {
            return Err(CompileError::Conversion);
        }
        let (engines, lists) = Engines::build(target, sources, true)?;
        let mut bytes = vec![0; HEADER];
        bytes[..FORMAT.len()].copy_from_slice(FORMAT.as_bytes());
        bytes[64] = match target.flavor {
            Flavor::Chromium => 1,
            Flavor::Gecko => 2,
            Flavor::WebKit => 3,
            Flavor::Ladybird => 4,
        };
        bytes[65] = u8::from(target.mobile);
        for (i, engine) in [engines.main, engines.stop, engines.keep]
            .into_iter()
            .enumerate()
        {
            let data = engine.serialize();
            if bytes.len() + data.len() > MAX_FILE {
                return Err(CompileError::TooLarge(MAX_FILE));
            }
            let pos = 68 + i * 4;
            bytes[pos..pos + 4].copy_from_slice(&(data.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&data);
            bytes.resize(bytes.len().next_multiple_of(8), 0);
        }
        let sha256 = Sha256::digest(&bytes).into();
        Ok(Compiled {
            bytes,
            sha256,
            lists,
        })
    })
    .unwrap_or(Err(CompileError::Conversion))
}

type Storage = Arc<dyn AsRef<[u8]> + Send + Sync>;
struct Section(Storage, Range<usize>);
impl AsRef<[u8]> for Section {
    fn as_ref(&self) -> &[u8] {
        &self.0.as_ref().as_ref()[self.1.clone()]
    }
}

fn stable<T: AsRef<[u8]> + Send + Sync + 'static>(owner: T) -> Storage {
    // AsRef alone does not guarantee that successive calls return the same
    // slice. Keep known immutable owners directly and snapshot other types.
    let any = &owner as &dyn Any;
    #[cfg(not(target_arch = "wasm32"))]
    if any.is::<memmap2::Mmap>() {
        return Arc::new(owner);
    }
    if any.is::<Vec<u8>>()
        || any.is::<Arc<[u8]>>()
        || any.is::<Box<[u8]>>()
        || any.is::<&'static [u8]>()
    {
        Arc::new(owner)
    } else {
        Arc::new(owner.as_ref().to_vec())
    }
}

/// Three immutable indexes shared between policies. Only the overlay changes
/// on a site switch. The pinned library is attached once on first use.
pub struct Base {
    pub(super) engines: Engines,
    pub(super) target: Target,
    pub(super) library: Arc<OnceLock<Arc<Library>>>,
}

impl Base {
    /// Verify the expected digest from the trusted manager before accessing
    /// any serialized engine. Files mapped here must remain immutable.
    pub fn open<T: AsRef<[u8]> + Send + Sync + 'static>(
        bytes: T,
        sha256: [u8; 32],
    ) -> Result<Arc<Self>, OpenError> {
        let owner = stable(bytes);
        let data = owner.as_ref().as_ref();
        if data.len() > MAX_FILE || <[u8; 32]>::from(Sha256::digest(data)) != sha256 {
            return Err(OpenError::Checksum);
        }
        if data.len() < HEADER || !data.starts_with(FORMAT.as_bytes()) || !compatible() {
            return Err(OpenError::Version);
        }
        let flavor = match data[64] {
            1 => Flavor::Chromium,
            2 => Flavor::Gecko,
            3 => Flavor::WebKit,
            4 => Flavor::Ladybird,
            _ => return Err(OpenError::Version),
        };
        if data[65] > 1
            || data[FORMAT.len()..64]
                .iter()
                .chain(&data[66..68])
                .any(|&v| v != 0)
        {
            return Err(OpenError::Version);
        }
        let target = Target {
            flavor,
            mobile: data[65] == 1,
        };
        let mut offset = HEADER;
        let mut next = |pos: usize| -> Result<Engine, OpenError> {
            let size = u32::from_le_bytes(
                data[pos..pos + 4]
                    .try_into()
                    .map_err(|_| OpenError::Damaged)?,
            ) as usize;
            if size < 40 || size > data.len().saturating_sub(offset) {
                return Err(OpenError::Damaged);
            }
            let end = offset + size;
            let part = Section(owner.clone(), offset..end);
            offset = end.next_multiple_of(8);
            if offset > data.len() || data[end..offset].iter().any(|&b| b != 0) {
                return Err(OpenError::Damaged);
            }
            let mut engine = Engine::default();
            // SAFETY: stable() admits only stable owners. Section keeps the
            // complete checked backing alive with a fixed, bounded subrange.
            unsafe { engine.deserialize_from_owner(part) }.map_err(|_| OpenError::Damaged)?;
            Ok(engine)
        };
        let mut engines = Engines {
            main: next(68)?,
            stop: next(72)?,
            keep: next(76)?,
        };
        if offset != data.len() {
            return Err(OpenError::Damaged);
        }
        let library = Arc::new(OnceLock::new());
        engines
            .main
            .use_resource_storage(super::library::Backend(library.clone()));
        Ok(Arc::new(Self {
            target,
            engines,
            library,
        }))
    }
}
