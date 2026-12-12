# pdfcraft-view3d

Layer L4. The engine side of 3D content in PDF: finding 3D annotations, reading their views, reading the structure of their U3D data, and drawing triangle scenes. It is pure Rust with no GPU or UI dependency, so it runs on the desktop, headless (automation, tests) and on the web (WASM). The behaviour comes from ISO 32000-2 §13.6 (3D artwork) and ECMA-363 (Universal 3D File Format, 4th edition), both public.

## What it does

- **`find`** lists every 3D annotation (`/Subtype /3D`) in page order. For each one it reports the rectangle, the 3D stream (directly or through a `/3DRef` dictionary), the format (`/Subtype /U3D`, `/PRC` or other), the views of `/VA` and the initial view. The initial view is the annotation's `/3DV`, else the stream's `/DV`, else the first view. Both selectors accept a view dictionary, an index, an internal-name string, and `/F`, `/L` and `/D`. Each view gives its external and internal names, its camera-to-world matrix `/C2W`, its centre-of-orbit distance `/CO` and its projection (`/P`: perspective field of view or orthographic scale). Malformed entries become `warnings` rather than errors.
- **`load`** turns an annotation into a `Model`: the U3D structure, the model tree, a scene and a starting `Orbit` camera (the initial view's, else one framing the scene). Because shapes are not decoded, the scene holds stand-in boxes for the bounds the U3D modifier chains declare, and `placeholder` says so.
- **`stream_data`** decodes a 3D stream, up to 256 MiB.
- **`u3d::parse`** reads the U3D file header (version, profile, character encoding, units scale), then the blocks of the declaration and continuation sections, including blocks nested in modifier chains. It returns:
  - the group, model, light and view nodes, with their parents, transforms and the resource each node shows;
  - the names of mesh, point set, line set, light, view, shader, material, texture and motion resources, and for meshes the declared face and position counts.

  **`U3dFile::tree`** turns the node hierarchy into an indented list for a model tree panel.
- **`render`** draws a `Scene` (triangle meshes with one colour each) into an RGBA image. It uses a z-buffer and flat shading lit from the camera, and gives the same pixels on every machine. **`Orbit`** turns, pans and zooms a camera around a target point. **`Camera`** can come from a PDF view (`View::camera`, from `/C2W`: the camera looks along its z axis, with its y axis pointing down), from `look_at`, or from `fit`, which frames the whole scene.

## What is missing

- **U3D geometry.** The meshes in CLOD base and progressive mesh continuation blocks are arithmetic-coded (ECMA-363 §10). They are counted but not decoded, so no U3D shape can be drawn yet. Point sets, line sets, shaders, materials, textures, lights and animation are also not decoded.
- **PRC data** (ISO 14739-1). It is identified but not read.
- **Clipping.** Triangles that reach behind the camera are skipped, not clipped. The renderer has no anti-aliasing, textures, lighting from the file, transparency or render modes (`/RM`), and ignores cross sections (`/SA`) and node overrides (`/NA`).
- **The viewer is basic.** View ▸ 3D content… opens a dialog with the annotation and view pickers, the model tree and a viewport: drag rotates, Shift-drag or the secondary button pans, the wheel zooms, and with the viewport focused the arrow keys rotate and + and − zoom. It draws the stand-in boxes, in a dialog rather than in place on the page. Missing: in-place activation (`/AS`, `/3DA`), posters, hiding parts from the tree, and automation tools.
- **Interoperability is untested.** No 3D file written by Acrobat or another producer has been tried yet. In particular, the reading of plain little-endian values in node and declaration blocks needs checking against such files.

## Limits

Every input is untrusted:

- **PDF objects:** at most 10,000 annotations per document and 1,024 views per stream. Following `/3DRef` stops after 4 steps.
- **U3D data:** at most 1,000,000 blocks, modifier chains nested 8 deep and 4,096 parents per node. A damaged block is skipped and recorded; truncation stops the read and keeps what was read before it.
- **Rendering:** at most 8192 × 4096 pixels and 4,000,000 triangles. Indices outside the mesh are an error. Non-finite coordinates are skipped, and the triangle's bounding box is clamped to the image before conversion.

## Tests

The tests are synthetic. They build U3D data byte by byte and cover:

- the header, nodes, modifier chains, resources and the tree;
- every prefix and single-byte mutations of the U3D data;
- damaged and short blocks, deep chains and parent cycles;
- annotations with `/3DRef`, `/DV` and `/3DV` in every form, malformed entries and self-referencing references;
- rendering: a camera from a PDF view, which way is up, depth order, orthographic projection, framing the scene, and invalid or extreme input.

No 3D sample files are added.
