// Independent native fontsrv executable. All service logic is Rust;
// original HarfBuzz and Skia are process-local glyph engine dependencies.
extern "C" int r9_fontsrv_main(int argc, char const* const* argv);
extern "C" int r9_mixed_main(int argc, char const* const* argv)
{
    return r9_fontsrv_main(argc, argv);
}
