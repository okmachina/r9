# 9space visual identity

![Glenda in a 16-bit-style space helmet](glenda-9space.png)

The mascot is a newly generated pixel-art interpretation of the astronaut Glenda drawing supplied by Sevki on 2 January 2027. It is not a claim to ownership of Glenda or a replacement for the Plan 9 mascot. Retain this provenance; confirm applicable underlying artwork/mascot licensing and naming permissions before releasing or redistributing as official branding. The supplied reference drawing itself is not included.

- `glenda-9space.png`: original 1254×1254 transparent generated artwork.
- `glenda-64.png`: terminal-sized 64×64 transparent indexed sprite, nearest-neighbour reduced and quantized to at most 16 colours (includes transparency). Scale with nearest-neighbour interpolation; no smoothing.
- `glenda-ansi.txt`: terminal splash rendered from the sprite using ANSI truecolour half blocks, 32 columns × approximately 16 rows; optional, not kernel console integration. The companion Rust/native splash is future work.

Palette direction: ivory, muted sage, teal/blue visor, charcoal outlines, small golden helmet details. No wordmark. Use the transparent sprite on both light and dark surfaces; inspect terminal contrast. The mascot is a proposed design asset, not proof of an implemented splash.
