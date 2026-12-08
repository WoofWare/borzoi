// The same declarations in namespaces that differ only by a `global` or an
// `Outer` segment: the root's `Demo`, `global.Demo` (C#'s `@global` escapes
// the keyword), and `Outer.Demo` and `Outer.global.Demo`, which an
// `open Outer` or an enclosing `namespace Outer` puts under a relative `Demo`
// and `global.Demo`. `Rooty` sits one level up in each: in the root
// namespace, in `global`, in `Outer` and in `Outer.global`. A root namespace
// `Hue` holds a class `Red`, beside which a project may declare a union `Hue`
// with a case `Red`. A namespace `Bare` holds a class `global`, which an
// `open Bare` puts in scope under the name a bare `global` shares.

namespace Bare
{
    public class @global
    {
        public static int Zero(int x) => x;
    }
}

public class Rooty
{
    public static int Zero(int x) => x;
}

namespace Hue
{
    public class Red
    {
    }
}

namespace Demo
{
    public static class Calc
    {
        public static int Zero(int x) => x;

        public static class Inner
        {
            public static int Zero(int x) => x;
        }
    }

    public class Thing
    {
    }

    public enum Color
    {
        Red,
        Blue,
    }

    [System.AttributeUsage(System.AttributeTargets.All)]
    public sealed class MarkAttribute : System.Attribute
    {
    }
}

namespace @global
{
    public class Rooty
    {
        public static int Zero(int x) => x;
    }
}

namespace Outer.Demo
{
    public static class Calc
    {
        public static int Zero(int x) => x;

        public static class Inner
        {
            public static int Zero(int x) => x;
        }
    }

    public class Thing
    {
    }

    public enum Color
    {
        Red,
        Blue,
    }

    [System.AttributeUsage(System.AttributeTargets.All)]
    public sealed class MarkAttribute : System.Attribute
    {
    }
}

namespace Outer
{
    public class Rooty
    {
        public static int Zero(int x) => x;
    }
}

namespace Outer.@global
{
    public class Rooty
    {
        public static int Zero(int x) => x;
    }
}

namespace @global.Demo
{
    public static class Calc
    {
        public static int Zero(int x) => x;

        public static class Inner
        {
            public static int Zero(int x) => x;
        }
    }

    public class Thing
    {
    }

    public enum Color
    {
        Red,
        Blue,
    }

    [System.AttributeUsage(System.AttributeTargets.All)]
    public sealed class MarkAttribute : System.Attribute
    {
    }
}

namespace Outer.@global.Demo
{
    public static class Calc
    {
        public static int Zero(int x) => x;

        public static class Inner
        {
            public static int Zero(int x) => x;
        }
    }

    public class Thing
    {
    }

    public enum Color
    {
        Red,
        Blue,
    }

    [System.AttributeUsage(System.AttributeTargets.All)]
    public sealed class MarkAttribute : System.Attribute
    {
    }
}
