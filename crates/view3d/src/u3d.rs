//! The block structure of U3D data (ECMA-363, Universal 3D File Format, 4th edition).
//!
//! This reads the file header, the declaration blocks that name the scene graph (group, model,
//! light and view nodes with their parents and transforms) and the names of resource
//! declarations, including blocks nested in modifier chains. It does not decode geometry: CLOD
//! mesh, point set and line set continuation blocks are arithmetic-coded and are only counted.

use serde::Serialize;

/// "U3D\0" read as a little-endian u32: the file header block type.
pub const FILE_HEADER: u32 = 0x0044_3355;
/// The most blocks read from one file (nested ones included).
pub const MAX_BLOCKS: usize = 1_000_000;
/// The most modifier chains nested inside each other.
pub const MAX_DEPTH: usize = 8;
/// The most parents read for one node.
pub const MAX_PARENTS: usize = 4096;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum U3dError {
    #[error("not U3D data (no file header block)")]
    NotU3d,
    #[error("U3D data truncated at byte {0}")]
    Truncated(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Group,
    Model,
    Light,
    View,
}

/// A parent of a node and the node's transform relative to it (column-major 4×4).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Parent {
    pub name: String,
    pub transform: [f32; 16],
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Node {
    pub kind: NodeKind,
    pub name: String,
    pub parents: Vec<Parent>,
    /// The resource the node shows: a model, light or view resource name.
    pub resource: Option<String>,
    /// For model nodes, the visibility flags (1 front, 2 back).
    pub visibility: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Mesh,
    PointSet,
    LineSet,
    Light,
    View,
    Shader,
    Material,
    Texture,
    Motion,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Resource {
    pub kind: ResourceKind,
    pub name: String,
    /// For meshes, the face and position counts of the declaration's maximum mesh description.
    pub faces: Option<u32>,
    pub positions: Option<u32>,
}

/// Bounds a modifier chain declares for what it holds (ECMA-363 §9.5.1).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Bounds {
    pub name: String,
    /// Centre x, y, z and radius.
    pub sphere: Option<[f32; 4]>,
    /// Minimum x, y, z, then maximum x, y, z.
    pub aabb: Option<[f32; 6]>,
}

/// One line of the model tree: a node at a depth below the scene root.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TreeEntry {
    pub name: String,
    pub kind: NodeKind,
    pub depth: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct U3dFile {
    pub version: (i16, i16),
    pub profile: u32,
    pub declaration_size: u32,
    pub file_size: u64,
    pub character_encoding: u32,
    pub units_scale: Option<f64>,
    pub nodes: Vec<Node>,
    pub resources: Vec<Resource>,
    /// Bounds declared by modifier chains, in file order.
    pub bounds: Vec<Bounds>,
    /// Geometry continuation blocks, which this reader does not decode.
    pub geometry_blocks: usize,
    /// Blocks of types this reader does not interpret (modifiers, priority updates, new types).
    pub other_blocks: usize,
    pub warnings: Vec<String>,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    /// Offset of `data` in the whole file, for error positions.
    base: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], base: usize) -> Self {
        Self { data, pos: 0, base }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], U3dError> {
        let end = self.pos.checked_add(n).filter(|e| *e <= self.data.len()).ok_or(U3dError::Truncated(self.base.saturating_add(self.pos)))?;
        let s = self.data.get(self.pos..end).ok_or(U3dError::Truncated(self.base.saturating_add(self.pos)))?;
        self.pos = end;
        Ok(s)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], U3dError> {
        let at = self.base.saturating_add(self.pos);
        <[u8; N]>::try_from(self.take(N)?).map_err(|_| U3dError::Truncated(at))
    }
    fn u16(&mut self) -> Result<u16, U3dError> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    fn i16(&mut self) -> Result<i16, U3dError> {
        Ok(i16::from_le_bytes(self.array()?))
    }
    fn u32(&mut self) -> Result<u32, U3dError> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    fn u64(&mut self) -> Result<u64, U3dError> {
        Ok(u64::from_le_bytes(self.array()?))
    }
    fn f32(&mut self) -> Result<f32, U3dError> {
        Ok(f32::from_le_bytes(self.array()?))
    }
    fn f64(&mut self) -> Result<f64, U3dError> {
        Ok(f64::from_le_bytes(self.array()?))
    }
    /// A U3D string: a u16 byte count, then the bytes (decoded lossily as UTF-8).
    fn string(&mut self) -> Result<String, U3dError> {
        let n = usize::from(self.u16()?);
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn align4(&mut self) {
        let pad = (4 - self.pos % 4) % 4;
        self.pos = self.pos.saturating_add(pad).min(self.data.len());
    }
    fn done(&self) -> bool {
        self.pos >= self.data.len()
    }
}

/// One block: type, data and (skipped) metadata, each padded to four bytes.
fn block<'a>(r: &mut Reader<'a>) -> Result<(u32, &'a [u8], usize), U3dError> {
    let ty = r.u32()?;
    let data_size = usize::try_from(r.u32()?).unwrap_or(usize::MAX);
    let meta_size = usize::try_from(r.u32()?).unwrap_or(usize::MAX);
    let offset = r.base.saturating_add(r.pos);
    let data = r.take(data_size)?;
    r.align4();
    r.take(meta_size)?;
    r.align4();
    Ok((ty, data, offset))
}

fn parents(r: &mut Reader<'_>, file: &mut U3dFile) -> Result<Vec<Parent>, U3dError> {
    let count = usize::try_from(r.u32()?).unwrap_or(usize::MAX);
    if count > MAX_PARENTS {
        file.warnings.push(format!("a node declares {count} parents; only {MAX_PARENTS} are read"));
    }
    let mut out = Vec::new();
    for _ in 0..count.min(MAX_PARENTS) {
        let name = r.string()?;
        let mut transform = [0f32; 16];
        for t in &mut transform {
            *t = r.f32()?;
        }
        out.push(Parent { name, transform });
    }
    Ok(out)
}

fn node(kind: NodeKind, data: &[u8], offset: usize, file: &mut U3dFile) -> Result<Node, U3dError> {
    let mut r = Reader::new(data, offset);
    let name = r.string()?;
    let parents = parents(&mut r, file)?;
    let (resource, visibility) = match kind {
        NodeKind::Group => (None, None),
        NodeKind::Model => {
            let res = r.string()?;
            (Some(res), Some(r.u32()?))
        }
        NodeKind::Light | NodeKind::View => (Some(r.string()?), None),
    };
    Ok(Node { kind, name, parents, resource, visibility })
}

fn resource(kind: ResourceKind, data: &[u8], offset: usize) -> Result<Resource, U3dError> {
    let mut r = Reader::new(data, offset);
    let name = r.string()?;
    let (mut faces, mut positions) = (None, None);
    if kind == ResourceKind::Mesh {
        // Chain index, then the maximum mesh description: attributes, face count, position count.
        let counts = (|| -> Result<(u32, u32), U3dError> {
            r.u32()?;
            r.u32()?;
            Ok((r.u32()?, r.u32()?))
        })();
        if let Ok((f, p)) = counts {
            faces = Some(f);
            positions = Some(p);
        }
    }
    Ok(Resource { kind, name, faces, positions })
}

fn blocks(r: &mut Reader<'_>, file: &mut U3dFile, depth: usize, count: &mut usize, limit: Option<usize>) -> Result<(), U3dError> {
    let mut read = 0usize;
    while !r.done() && limit.is_none_or(|l| read < l) {
        if *count >= MAX_BLOCKS {
            file.warnings.push(format!("stopped after {MAX_BLOCKS} blocks"));
            return Ok(());
        }
        *count += 1;
        read += 1;
        let (ty, data, offset) = block(r)?;
        // A block that can't be read is skipped and recorded; the rest of the file still counts.
        if let Err(e) = interpret(ty, data, offset, file, depth, count) {
            file.warnings.push(format!("block {ty:#010x} at byte {offset}: {e}"));
        }
    }
    Ok(())
}

fn interpret(ty: u32, data: &[u8], offset: usize, file: &mut U3dFile, depth: usize, count: &mut usize) -> Result<(), U3dError> {
    let res = |k| resource(k, data, offset);
    match ty {
        0xFFFF_FF14 => {
            // Modifier chain: name, type, attributes, optional bounds, padding, then nested blocks.
            if depth >= MAX_DEPTH {
                file.warnings.push(format!("modifier chains nested deeper than {MAX_DEPTH} are skipped"));
                return Ok(());
            }
            let mut c = Reader::new(data, offset);
            let name = c.string()?;
            c.u32()?;
            let attributes = c.u32()?;
            let mut floats = |n: usize| -> Result<Vec<f32>, U3dError> { (0..n).map(|_| c.f32()).collect() };
            let sphere = if attributes & 1 != 0 { <[f32; 4]>::try_from(floats(4)?).ok() } else { None };
            let aabb = if attributes & 2 != 0 { <[f32; 6]>::try_from(floats(6)?).ok() } else { None };
            if sphere.is_some() || aabb.is_some() {
                file.bounds.push(Bounds { name, sphere, aabb });
            }
            c.align4();
            let n = usize::try_from(c.u32()?).unwrap_or(usize::MAX);
            blocks(&mut c, file, depth + 1, count, Some(n))?;
        }
        0xFFFF_FF21 => {
            let n = node(NodeKind::Group, data, offset, file)?;
            file.nodes.push(n);
        }
        0xFFFF_FF22 => {
            let n = node(NodeKind::Model, data, offset, file)?;
            file.nodes.push(n);
        }
        0xFFFF_FF23 => {
            let n = node(NodeKind::Light, data, offset, file)?;
            file.nodes.push(n);
        }
        0xFFFF_FF24 => {
            let n = node(NodeKind::View, data, offset, file)?;
            file.nodes.push(n);
        }
        0xFFFF_FF31 => file.resources.push(res(ResourceKind::Mesh)?),
        0xFFFF_FF36 => file.resources.push(res(ResourceKind::PointSet)?),
        0xFFFF_FF37 => file.resources.push(res(ResourceKind::LineSet)?),
        0xFFFF_FF51 => file.resources.push(res(ResourceKind::Light)?),
        0xFFFF_FF52 => file.resources.push(res(ResourceKind::View)?),
        0xFFFF_FF53 => file.resources.push(res(ResourceKind::Shader)?),
        0xFFFF_FF54 => file.resources.push(res(ResourceKind::Material)?),
        0xFFFF_FF55 => file.resources.push(res(ResourceKind::Texture)?),
        0xFFFF_FF56 => file.resources.push(res(ResourceKind::Motion)?),
        0xFFFF_FF3B | 0xFFFF_FF3C | 0xFFFF_FF3E | 0xFFFF_FF3F | 0xFFFF_FF5C => file.geometry_blocks += 1,
        FILE_HEADER => file.warnings.push(format!("extra file header block at byte {offset}")),
        _ => file.other_blocks += 1,
    }
    Ok(())
}

/// Read the structure of U3D data. A file without a valid header is an error; a damaged block
/// after it stops the read and is recorded in `warnings`, keeping what was read before it.
pub fn parse(data: &[u8]) -> Result<U3dFile, U3dError> {
    let mut r = Reader::new(data, 0);
    let (ty, header, offset) = block(&mut r).map_err(|_| U3dError::NotU3d)?;
    if ty != FILE_HEADER {
        return Err(U3dError::NotU3d);
    }
    let mut h = Reader::new(header, offset);
    let mut file = U3dFile {
        version: (h.i16()?, h.i16()?),
        profile: h.u32()?,
        declaration_size: h.u32()?,
        file_size: h.u64()?,
        character_encoding: h.u32()?,
        ..U3dFile::default()
    };
    if file.profile & 0x8 != 0 {
        file.units_scale = h.f64().ok().filter(|s| s.is_finite() && *s > 0.0);
    }
    let mut count = 1;
    if let Err(e) = blocks(&mut r, &mut file, 0, &mut count, None) {
        file.warnings.push(format!("stopped reading: {e}"));
    }
    Ok(file)
}

impl U3dFile {
    /// The node hierarchy as an indented list, children after their first parent. Nodes whose
    /// parent is unnamed or unknown are roots; cycles are cut.
    pub fn tree(&self) -> Vec<TreeEntry> {
        use std::collections::HashMap;
        let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, n) in self.nodes.iter().enumerate() {
            by_name.entry(n.name.as_str()).or_default().push(i);
        }
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        let mut roots = Vec::new();
        for (i, n) in self.nodes.iter().enumerate() {
            let parent = n.parents.first().map(|p| p.name.as_str()).filter(|p| !p.is_empty()).and_then(|p| by_name.get(p)).and_then(|v| v.first());
            match parent.and_then(|p| children.get_mut(*p)) {
                Some(c) if parent != Some(&i) => c.push(i),
                _ => roots.push(i),
            }
        }
        let mut out = Vec::new();
        let mut seen = vec![false; self.nodes.len()];
        // Roots first; then anything only reachable through a cycle, so every node is listed once.
        for start in roots.into_iter().chain(0..self.nodes.len()) {
            let mut stack = vec![(start, 0usize)];
            while let Some((i, depth)) = stack.pop() {
                match seen.get_mut(i) {
                    Some(s) if !*s => *s = true,
                    _ => continue,
                }
                let Some(n) = self.nodes.get(i) else { continue };
                out.push(TreeEntry { name: n.name.clone(), kind: n.kind, depth });
                if let Some(c) = children.get(i) {
                    stack.extend(c.iter().rev().map(|&j| (j, depth.saturating_add(1))));
                }
            }
        }
        out
    }
}
