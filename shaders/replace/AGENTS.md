# Replacement shaders

- Read [the binding contract](README.md) before changing HLSL, `.views`, or
  `.interface` sidecars. Preserve the shader's stage, resource slots, and
  descriptor layout. The launcher build compiles both heap sizes.
- Keep source edits and their sidecars together. Leave compiled DXIL in the
  build output. Existing source-only replacements are not benchmark inputs.
- Check a replacement against matching frames. Confirm the expected variant
  loaded and that the log shows no binding refusal before interpreting a frame
  comparison or timing.
