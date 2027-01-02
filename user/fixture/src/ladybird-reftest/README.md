# Native Ladybird reference fixture
These six HTML files are unmodified copies of Ladybird's
`Tests/LibWeb/Ref/input/color-rgb.html` and
`Tests/LibWeb/Ref/expected/color-rgb-ref.html`,
`Tests/LibWeb/Ref/input/color-hwb.html`,
`Tests/LibWeb/Ref/expected/color-hwb-ref.html`,
`Tests/LibWeb/Ref/input/color-oklch.html`, and
`Tests/LibWeb/Ref/expected/color-oklch-ref.html` at pinned commit
`0c23a87c218d70221dbcd3380a990470c8609e74`. The license is copied
from that same commit. This guest HTTP fixture needs the tiny copies
even in ordinary builds without the Ladybird source tree; native CI
verifies the original pinned archive files and rejects any difference
between the fetched HTML bytes and the original files. Each pair of
documents must be independently fetched, parsed, laid out, rendered
and compared, not replaced by fixture-specific drawing instructions.
