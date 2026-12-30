// Exact upstream ownership entrypoints extracted from AK/FFIHelpers.cpp
// and LibWeb/CSS/StyleValues/StyleValue.cpp at the pinned Ladybird revision.
#include <AK/Utf16String.h>
#include <AK/Utf16FlyString.h>
extern "C" void ladybird_utf16_string_unref(FlatPtr raw)
{
    AK::Utf16String::unref_raw(raw);
}
extern "C" void ladybird_utf16_fly_string_unref(size_t raw)
{
    AK::Utf16FlyString::unref_raw(raw);
}
