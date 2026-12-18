<#
.SYNOPSIS
  Read-only NVIDIA display scaling diagnostic.

.DESCRIPTION
  Prints the saved pre-Surround snapshot, live NVAPI display config scaling
  values, and each display's NvAPI_DISP_GetScalingCaps /
  GetScalingCapsOverride state.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\scripts\nvapi-scaling-diag.ps1

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\scripts\nvapi-scaling-diag.ps1 -DisplayId 0x12345678
#>
param(
    [uint32]$DisplayId = 0
)

$ErrorActionPreference = 'Stop'

$typeDefinition = @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public sealed class NvScalingDiag : IDisposable
{
    const uint ID_INITIALIZE = 0x0150E828;
    const uint ID_UNLOAD = 0xD22BDD7E;
    const uint ID_GET_DISPLAY_ID_BY_NAME = 0xAE457190;
    const uint ID_DISP_GET_DISPLAY_CONFIG = 0x11ABCCF8;
    const uint ID_DISP_SET_DISPLAY_CONFIG = 0x5D8CF8DE;
    const uint ID_DISP_GET_SCALING_CAPS = 0xF17985ED;
    const uint ID_DISP_GET_SCALING_CAPS_OVERRIDE = 0x0BB06808;
    const uint ID_DISP_SET_SCALING_CAPS_OVERRIDE = 0xC89D5384;
    const uint ID_RESTART_DISPLAY_DRIVER = 0xB4B26B65;

    const uint CAPS_V2_VER = 0x00020020; // sizeof(NV_GET_SCALING_CAPS_V2)=32, version 2
    const uint CAPS_V1_VER = 0x00010008; // sizeof(NV_GET_SCALING_CAPS_V1)=8, version 1
    const uint PATH_V2_VER = 0x00020030; // sizeof(NV_DISPLAYCONFIG_PATH_INFO_V2)=48, version 2
    const uint DETAIL_V1_VER = 0x00010080; // sizeof(NV_DISPLAYCONFIG_PATH_ADVANCED_TARGET_INFO_V1)=128, version 1

    public const uint NV_DISPLAYCONFIG_VALIDATE_ONLY = 0x00000001;
    public const uint NV_DISPLAYCONFIG_SAVE_TO_PERSISTENCE = 0x00000002;
    public const uint NV_DISPLAYCONFIG_DRIVER_RELOAD_ALLOWED = 0x00000004;
    public const uint NV_DISPLAYCONFIG_FORCE_MODE_ENUMERATION = 0x00000008;
    public const uint NV_DISPLAYCONFIG_FORCE_COMMIT_VIDPN = 0x00000010;

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr LoadLibraryW(string lpFileName);

    [DllImport("kernel32.dll", CharSet = CharSet.Ansi, SetLastError = true)]
    static extern IntPtr GetProcAddress(IntPtr hModule, string procName);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool FreeLibrary(IntPtr hModule);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    delegate IntPtr QueryInterfaceFn(uint id);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    delegate int InitFn();

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    delegate int UnloadFn();

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    delegate int GetDisplayIdByNameFn(IntPtr name, ref uint displayId);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    delegate int GetDisplayConfigFn(ref uint pathCount, IntPtr paths);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    delegate int SetDisplayConfigFn(uint pathCount, IntPtr paths, uint flags);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    delegate int GetScalingCapsFn(uint displayId, IntPtr caps);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    delegate int SetScalingCapsOverrideFn(uint displayId, IntPtr caps, uint preferredScaling);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    delegate int RestartDisplayDriverFn();

    [DllImport("user32.dll")]
    static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct DEVMODEW
    {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
        public string dmDeviceName;
        public ushort dmSpecVersion;
        public ushort dmDriverVersion;
        public ushort dmSize;
        public ushort dmDriverExtra;
        public uint dmFields;
        public short dmOrientation;
        public short dmPaperSize;
        public short dmPaperLength;
        public short dmPaperWidth;
        public short dmScale;
        public short dmCopies;
        public short dmDefaultSource;
        public short dmPrintQuality;
        public short dmColor;
        public short dmDuplex;
        public short dmYResolution;
        public short dmTTOption;
        public short dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
        public string dmFormName;
        public ushort dmLogPixels;
        public uint dmBitsPerPel;
        public uint dmPelsWidth;
        public uint dmPelsHeight;
        public uint dmDisplayFlags;
        public uint dmDisplayFrequency;
        public uint dmICMMethod;
        public uint dmICMIntent;
        public uint dmMediaType;
        public uint dmDitherType;
        public uint dmReserved1;
        public uint dmReserved2;
        public uint dmPanningWidth;
        public uint dmPanningHeight;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool EnumDisplaySettingsW(string deviceName, uint modeNum, ref DEVMODEW devMode);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern int ChangeDisplaySettingsExW(string deviceName, ref DEVMODEW devMode, IntPtr hwnd,
                                               uint flags, IntPtr lParam);

    IntPtr module;
    UnloadFn unload;
    GetDisplayIdByNameFn getDisplayIdByName;
    GetDisplayConfigFn getDisplayConfig;
    SetDisplayConfigFn setDisplayConfig;
    GetScalingCapsFn getScalingCaps;
    GetScalingCapsFn getScalingCapsOverride;
    SetScalingCapsOverrideFn setScalingCapsOverride;
    RestartDisplayDriverFn restartDisplayDriver;
    QueryInterfaceFn queryInterface;
    Dictionary<uint, uint> liveScalings = new Dictionary<uint, uint>();

    T GetDelegate<T>(IntPtr address) where T : class
    {
        if (address == IntPtr.Zero)
        {
            throw new Exception("NVAPI function is unavailable in this driver");
        }
        return (T)(object)Marshal.GetDelegateForFunctionPointer(address, typeof(T));
    }

    IntPtr Lookup(uint id, string name)
    {
        IntPtr p = queryInterface(id);
        if (p == IntPtr.Zero)
        {
            throw new Exception(name + " (0x" + id.ToString("X8") + ") is unavailable in this driver");
        }
        return p;
    }

    public NvScalingDiag()
    {
        module = LoadLibraryW("nvapi64.dll");
        if (module == IntPtr.Zero)
        {
            throw new Exception("nvapi64.dll is not available (no NVIDIA driver?)");
        }
        IntPtr qi = GetProcAddress(module, "nvapi_QueryInterface");
        if (qi == IntPtr.Zero)
        {
            FreeLibrary(module);
            throw new Exception("nvapi_QueryInterface export not found");
        }
        queryInterface = GetDelegate<QueryInterfaceFn>(qi);
        InitFn init = GetDelegate<InitFn>(Lookup(ID_INITIALIZE, "NvAPI_Initialize"));
        int rc = init();
        if (rc != 0)
        {
            FreeLibrary(module);
            throw new Exception("NvAPI_Initialize failed (rc=" + rc + ")");
        }

        IntPtr unloadPtr = queryInterface(ID_UNLOAD);
        if (unloadPtr != IntPtr.Zero)
        {
            unload = GetDelegate<UnloadFn>(unloadPtr);
        }
        getDisplayIdByName = GetDelegate<GetDisplayIdByNameFn>(Lookup(ID_GET_DISPLAY_ID_BY_NAME, "NvAPI_DISP_GetDisplayIdByDisplayName"));
        getDisplayConfig = GetDelegate<GetDisplayConfigFn>(Lookup(ID_DISP_GET_DISPLAY_CONFIG, "NvAPI_DISP_GetDisplayConfig"));
        getScalingCaps = GetDelegate<GetScalingCapsFn>(Lookup(ID_DISP_GET_SCALING_CAPS, "NvAPI_DISP_GetScalingCaps"));
        IntPtr setCfg = queryInterface(ID_DISP_SET_DISPLAY_CONFIG);
        if (setCfg != IntPtr.Zero)
        {
            setDisplayConfig = GetDelegate<SetDisplayConfigFn>(setCfg);
        }
        IntPtr getOv = queryInterface(ID_DISP_GET_SCALING_CAPS_OVERRIDE);
        if (getOv != IntPtr.Zero)
        {
            getScalingCapsOverride = GetDelegate<GetScalingCapsFn>(getOv);
        }
        IntPtr setOv = queryInterface(ID_DISP_SET_SCALING_CAPS_OVERRIDE);
        if (setOv != IntPtr.Zero)
        {
            setScalingCapsOverride = GetDelegate<SetScalingCapsOverrideFn>(setOv);
        }
        IntPtr restart = queryInterface(ID_RESTART_DISPLAY_DRIVER);
        if (restart != IntPtr.Zero)
        {
            restartDisplayDriver = GetDelegate<RestartDisplayDriverFn>(restart);
        }
    }

    static void Zero(IntPtr p, int size)
    {
        Marshal.Copy(new byte[size], 0, p, size);
    }

    public uint GetDisplayIdForGdi(string gdiName)
    {
        IntPtr name = Marshal.StringToHGlobalAnsi(gdiName);
        try
        {
            uint id = 0;
            int rc = getDisplayIdByName(name, ref id);
            if (rc != 0 || id == 0)
            {
                throw new Exception("GetDisplayIdByDisplayName('" + gdiName + "') failed (rc=" + rc + ")");
            }
            return id;
        }
        finally
        {
            Marshal.FreeHGlobal(name);
        }
    }

    public class CapsInfo
    {
        public bool Ok;
        public bool IsOverride;
        public int Rc;
        public int Version;
        public uint F0;
        public uint F1;
        public uint F2;
        public uint F3;
        public uint F4;
        public uint DefaultScaling;
        public uint CurrentScaling;

        public string Describe()
        {
            string kind = IsOverride ? "override caps" : "caps";
            if (!Ok)
            {
                return kind + ": query failed (rc=" + Rc + ")";
            }
            if (Version == 1)
            {
                return kind + " v1: gpu=" + Bit(F0, 0)
                    + " gpuAspect=" + Bit(F0, 1)
                    + " monitorScaling=" + Bit(F0, 2)
                    + " center=" + Bit(F0, 3);
            }
            return kind + " v2: gpuFull/toNative=" + Bit(F0, 0)
                + " gpuAspect=" + Bit(F1, 0)
                + " monitorScaling/gpuClosest=" + Bit(F2, 0)
                + " center/gpuScanoutToNative=" + Bit(F3, 0)
                + " gpuAspectClosest=" + Bit(F4, 0)
                + " gpuScanoutClosest=" + Bit(F4, 1)
                + " gpuInteger=" + Bit(F4, 2)
                + " default=" + ScalingName(DefaultScaling)
                + " current=" + ScalingName(CurrentScaling);
        }

        public bool Supports(uint scaling)
        {
            if (!Ok)
            {
                return false;
            }
            if (Version == 1)
            {
                switch (scaling)
                {
                    case 1: return Bit(F0, 2) != 0 || Bit(F0, 0) != 0;
                    case 2: return Bit(F0, 0) != 0;
                    case 3: return Bit(F0, 3) != 0;
                    case 5: return Bit(F0, 1) != 0;
                    default: return false;
                }
            }
            switch (scaling)
            {
                case 1: return Bit(F2, 0) != 0;
                case 2: return Bit(F0, 0) != 0;
                case 3: return Bit(F3, 0) != 0;
                case 5: return Bit(F1, 0) != 0;
                case 6: return Bit(F4, 0) != 0;
                case 7: return Bit(F4, 1) != 0;
                case 8: return Bit(F4, 2) != 0;
                default: return false;
            }
        }

        static int Bit(uint value, int bit)
        {
            return (int)((value >> bit) & 1u);
        }

        static string ScalingName(uint value)
        {
            switch (value)
            {
                case 0: return "DEFAULT(0)";
                case 1: return "GPU_SCALING_TO_CLOSEST/MONITOR(1)";
                case 2: return "GPU_SCALING_TO_NATIVE(2)";
                case 3: return "GPU_SCANOUT_TO_NATIVE/CENTERED(3)";
                case 5: return "GPU_ASPECT_TO_NATIVE(5)";
                case 6: return "GPU_ASPECT_TO_CLOSEST(6)";
                case 7: return "GPU_SCANOUT_TO_CLOSEST(7)";
                case 8: return "GPU_INTEGER(8)";
                default: return value.ToString();
            }
        }
    }

    CapsInfo QueryCaps(uint displayId, bool isOverride)
    {
        CapsInfo result = new CapsInfo();
        result.IsOverride = isOverride;
        IntPtr buffer = Marshal.AllocHGlobal(32);
        try
        {
            GetScalingCapsFn fn = isOverride ? getScalingCapsOverride : getScalingCaps;
            if (fn == null)
            {
                result.Rc = -999;
                return result;
            }

            Zero(buffer, 32);
            Marshal.WriteInt32(buffer, 0, unchecked((int)CAPS_V2_VER));
            int rc = fn(displayId, buffer);
            if (rc == 0)
            {
                result.Ok = true;
                result.Rc = rc;
                result.Version = 2;
                result.F0 = ReadU32(buffer, 4);
                result.F1 = ReadU32(buffer, 8);
                result.F2 = ReadU32(buffer, 12);
                result.F3 = ReadU32(buffer, 16);
                result.F4 = ReadU32(buffer, 20);
                result.DefaultScaling = ReadU32(buffer, 24);
                result.CurrentScaling = ReadU32(buffer, 28);
                return result;
            }
            int v2rc = rc;

            Zero(buffer, 8);
            Marshal.WriteInt32(buffer, 0, unchecked((int)CAPS_V1_VER));
            rc = fn(displayId, buffer);
            if (rc == 0)
            {
                result.Ok = true;
                result.Rc = rc;
                result.Version = 1;
                result.F0 = ReadU32(buffer, 4);
                return result;
            }
            result.Rc = v2rc;
            return result;
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }

    public CapsInfo GetCaps(uint displayId)
    {
        return QueryCaps(displayId, false);
    }

    public CapsInfo GetOverrideCaps(uint displayId)
    {
        return QueryCaps(displayId, true);
    }

    static uint ReadU32(IntPtr basePtr, int offset)
    {
        return unchecked((uint)Marshal.ReadInt32(basePtr, offset));
    }

    static void SetFlagField(IntPtr buffer, int fieldIndex, int bit)
    {
        Marshal.WriteInt32(buffer, 4 + fieldIndex * 4, 1 << bit);
    }

    public sealed class OpResult
    {
        public int Rc;
        public string Info;

        public OpResult(int rc, string info)
        {
            Rc = rc;
            Info = info;
        }
    }

    static bool ScalingBit(uint scaling, out int fieldIndex, out int bitIndex)
    {
        switch (scaling)
        {
            case 1: fieldIndex = 2; bitIndex = 0; return true; // monitor scaling / gpu to closest
            case 2: fieldIndex = 0; bitIndex = 0; return true; // gpu full screen
            case 3: fieldIndex = 3; bitIndex = 0; return true; // centered
            case 5: fieldIndex = 1; bitIndex = 0; return true; // gpu aspect
            case 6: fieldIndex = 4; bitIndex = 0; return true; // aspect closest
            case 7: fieldIndex = 4; bitIndex = 1; return true; // centered closest
            case 8: fieldIndex = 4; bitIndex = 2; return true; // integer
            default: fieldIndex = 0; bitIndex = 0; return false;
        }
    }

    // Calls NvAPI_DISP_SetScalingCapsOverride with only the requested scaling
    // capability bit set, as expected by the driver. Returns the NVAPI status.
    public int TrySetOverride(uint displayId, uint preferredScaling)
    {
        return TrySetOverrideCaps(displayId, preferredScaling, false, true).Rc;
    }

    // Tests NvAPI_DISP_SetScalingCapsOverride variants:
    //  - forceOverride=true: zeroed caps with only the preferred scaling bit set
    //  - forceOverride=false: read override caps (or fall back to live caps) and
    //    change only default/current scaling, matching nvapi-cli's default path.
    public OpResult TrySetOverrideCaps(uint displayId, uint preferredScaling, bool useV1, bool forceOverride)
    {
        if (setScalingCapsOverride == null)
        {
            return new OpResult(-999, "NvAPI_DISP_SetScalingCapsOverride unavailable");
        }
        int fieldIndex = 0;
        int bitIndex = 0;
        bool supported = ScalingBit(preferredScaling, out fieldIndex, out bitIndex);
        if (!supported || (useV1 && preferredScaling == 8))
        {
            return new OpResult(-998, "unsupported preferred scaling " + preferredScaling + " for v" + (useV1 ? "1" : "2"));
        }

        int size = useV1 ? 8 : 32;
        IntPtr buffer = Marshal.AllocHGlobal(size);
        try
        {
            Zero(buffer, size);
            Marshal.WriteInt32(buffer, 0, unchecked((int)(useV1 ? CAPS_V1_VER : CAPS_V2_VER)));
            string source = "force-minimal";
            if (!forceOverride)
            {
                bool haveCaps = false;
                if (getScalingCapsOverride != null)
                {
                    int rcOv = getScalingCapsOverride(displayId, buffer);
                    if (rcOv == 0)
                    {
                        uint flagsWord = ReadU32(buffer, 4);
                        if (flagsWord != 0)
                        {
                            haveCaps = true;
                            source = "existing-override";
                        }
                    }
                }
                if (!haveCaps)
                {
                    Zero(buffer, size);
                    Marshal.WriteInt32(buffer, 0, unchecked((int)(useV1 ? CAPS_V1_VER : CAPS_V2_VER)));
                    int rcCaps = getScalingCaps(displayId, buffer);
                    if (rcCaps != 0)
                    {
                        return new OpResult(rcCaps, "GetScalingCaps failed for preserve override (rc=" + rcCaps + ")");
                    }
                    source = "live-caps";
                }
            }
            else
            {
                if (useV1)
                {
                    uint v1Bit = 0;
                    switch (preferredScaling)
                    {
                        case 1: v1Bit = 1u << 2; break;
                        case 2: v1Bit = 1u << 0; break;
                        case 3: v1Bit = 1u << 3; break;
                        case 5: v1Bit = 1u << 1; break;
                        case 6: v1Bit = 1u << 2; break;
                        case 7: v1Bit = 1u << 3; break;
                    }
                    Marshal.WriteInt32(buffer, 4, unchecked((int)v1Bit));
                }
                else
                {
                    SetFlagField(buffer, fieldIndex, bitIndex);
                }
            }
            if (!useV1)
            {
                Marshal.WriteInt32(buffer, 24, unchecked((int)preferredScaling));
                Marshal.WriteInt32(buffer, 28, unchecked((int)preferredScaling));
            }
            string label = "override display 0x" + displayId.ToString("X8") + " v" + (useV1 ? "1" : "2")
                + " " + source + " preferred=" + preferredScaling;
            int rc = setScalingCapsOverride(displayId, buffer, preferredScaling);
            return new OpResult(rc, label + " rc=" + rc);
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }

    public string ReadDisplayConfig()
    {
        List<IntPtr> allocations = new List<IntPtr>();
        liveScalings.Clear();
        try
        {
            uint count = 0;
            int rc = getDisplayConfig(ref count, IntPtr.Zero);
            if (rc != 0 || count == 0)
            {
                return "GetDisplayConfig(count) failed (rc=" + rc + ", count=" + count + ")";
            }
            int n = (int)count;
            IntPtr paths = Marshal.AllocHGlobal(n * 48);
            allocations.Add(paths);
            Zero(paths, n * 48);
            IntPtr sources = Marshal.AllocHGlobal(n * 32);
            allocations.Add(sources);
            Zero(sources, n * 32);

            for (int i = 0; i < n; i++)
            {
                IntPtr p = AddPtr(paths, i * 48);
                Marshal.WriteInt32(p, 0, unchecked((int)PATH_V2_VER));
                Marshal.WriteIntPtr(p, 24, AddPtr(sources, i * 32));
            }

            uint pathCount = count;
            rc = getDisplayConfig(ref pathCount, paths);
            if (rc != 0)
            {
                return "GetDisplayConfig(paths) failed (rc=" + rc + ")";
            }
            if (pathCount > count)
            {
                pathCount = count;
            }

            IntPtr[] targetBases = new IntPtr[pathCount];
            for (int i = 0; i < (int)pathCount; i++)
            {
                IntPtr p = AddPtr(paths, i * 48);
                int targetCount = Marshal.ReadInt32(p, 8);
                if (targetCount < 0)
                {
                    targetCount = 0;
                }
                Marshal.WriteIntPtr(p, 24, AddPtr(sources, i * 32));
                if (targetCount > 0)
                {
                    IntPtr targets = Marshal.AllocHGlobal(targetCount * 24);
                    allocations.Add(targets);
                    Zero(targets, targetCount * 24);
                    IntPtr details = Marshal.AllocHGlobal(targetCount * 128);
                    allocations.Add(details);
                    Zero(details, targetCount * 128);
                    for (int j = 0; j < targetCount; j++)
                    {
                        IntPtr t = AddPtr(targets, j * 24);
                        IntPtr d = AddPtr(details, j * 128);
                        Marshal.WriteIntPtr(t, 8, d);
                        Marshal.WriteInt32(d, 0, unchecked((int)DETAIL_V1_VER));
                    }
                    Marshal.WriteIntPtr(p, 16, targets);
                    targetBases[i] = targets;
                }
                else
                {
                    Marshal.WriteIntPtr(p, 16, IntPtr.Zero);
                    targetBases[i] = IntPtr.Zero;
                }
            }

            uint fillCount = pathCount;
            rc = getDisplayConfig(ref fillCount, paths);
            if (rc != 0)
            {
                return "GetDisplayConfig(fill) failed (rc=" + rc + ")";
            }

            StringBuilder sb = new StringBuilder();
            for (int i = 0; i < (int)fillCount && i < n; i++)
            {
                IntPtr p = AddPtr(paths, i * 48);
                IntPtr sm = AddPtr(sources, i * 32);
                uint width = ReadU32(sm, 0);
                uint height = ReadU32(sm, 4);
                int targetCount = Marshal.ReadInt32(p, 8);
                IntPtr targets = Marshal.ReadIntPtr(p, 16);
                if (targets == IntPtr.Zero)
                {
                    targets = targetBases[i];
                }
                if (targetCount <= 0 || targets == IntPtr.Zero)
                {
                    sb.AppendLine("  path " + i + ": source " + width + "x" + height + " (no targets)");
                    continue;
                }
                for (int j = 0; j < targetCount; j++)
                {
                    IntPtr t = AddPtr(targets, j * 24);
                    uint displayId = ReadU32(t, 0);
                    IntPtr detail = Marshal.ReadIntPtr(t, 8);
                    uint scaling = 0;
                    uint refresh1k = 0;
                    if (detail != IntPtr.Zero)
                    {
                        scaling = ReadU32(detail, 8);
                        refresh1k = ReadU32(detail, 12);
                        liveScalings[displayId] = scaling;
                    }
                    sb.AppendLine("  path " + i + " target " + j + ": displayId=0x"
                        + displayId.ToString("X8") + " source=" + width + "x" + height
                        + " refresh1k=" + refresh1k + " scaling=" + scaling
                        + " (" + ScalingName(scaling) + ")");
                }
            }
            return sb.ToString().TrimEnd();
        }
        finally
        {
            foreach (IntPtr p in allocations)
            {
                Marshal.FreeHGlobal(p);
            }
        }
    }

    public int GetLiveScaling(uint displayId)
    {
        ReadDisplayConfig();
        uint value;
        if (liveScalings.TryGetValue(displayId, out value))
        {
            return unchecked((int)value);
        }
        return -1;
    }

    // Reads the live DisplayConfig, changes the scaling for one display (and optionally
    // sanitizes output-only fields exactly like Sim Display's fallback paths), then calls
    // NvAPI_DISP_SetDisplayConfig with caller-supplied flags (validate vs commit).
    public OpResult SetDisplayConfigScaling(uint displayId, uint scaling, bool sanitize, uint flags)
    {
        if (setDisplayConfig == null)
        {
            return new OpResult(-999, "NvAPI_DISP_SetDisplayConfig unavailable");
        }
        List<IntPtr> allocations = new List<IntPtr>();
        try
        {
            uint count = 0;
            int rc = getDisplayConfig(ref count, IntPtr.Zero);
            if (rc != 0 || count == 0)
            {
                return new OpResult(rc, "GetDisplayConfig(count) failed (rc=" + rc + ", count=" + count + ")");
            }
            int n = (int)count;
            IntPtr paths = Marshal.AllocHGlobal(n * 48);
            allocations.Add(paths);
            Zero(paths, n * 48);
            IntPtr sources = Marshal.AllocHGlobal(n * 32);
            allocations.Add(sources);
            Zero(sources, n * 32);
            for (int i = 0; i < n; i++)
            {
                IntPtr p = AddPtr(paths, i * 48);
                Marshal.WriteInt32(p, 0, unchecked((int)PATH_V2_VER));
                Marshal.WriteIntPtr(p, 24, AddPtr(sources, i * 32));
            }

            uint pathCount = count;
            rc = getDisplayConfig(ref pathCount, paths);
            if (rc != 0)
            {
                return new OpResult(rc, "GetDisplayConfig(paths) failed (rc=" + rc + ")");
            }
            if (pathCount > count)
            {
                pathCount = count;
            }

            IntPtr[] targetBases = new IntPtr[n];
            for (int i = 0; i < (int)pathCount; i++)
            {
                IntPtr p = AddPtr(paths, i * 48);
                int targetCount = Marshal.ReadInt32(p, 8);
                if (targetCount < 0)
                {
                    targetCount = 0;
                }
                Marshal.WriteIntPtr(p, 24, AddPtr(sources, i * 32));
                if (targetCount > 0)
                {
                    IntPtr targets = Marshal.AllocHGlobal(targetCount * 24);
                    allocations.Add(targets);
                    Zero(targets, targetCount * 24);
                    IntPtr details = Marshal.AllocHGlobal(targetCount * 128);
                    allocations.Add(details);
                    Zero(details, targetCount * 128);
                    for (int j = 0; j < targetCount; j++)
                    {
                        IntPtr t = AddPtr(targets, j * 24);
                        IntPtr d = AddPtr(details, j * 128);
                        Marshal.WriteIntPtr(t, 8, d);
                        Marshal.WriteInt32(d, 0, unchecked((int)DETAIL_V1_VER));
                    }
                    Marshal.WriteIntPtr(p, 16, targets);
                    targetBases[i] = targets;
                }
                else
                {
                    Marshal.WriteIntPtr(p, 16, IntPtr.Zero);
                    targetBases[i] = IntPtr.Zero;
                }
            }

            uint fillCount = pathCount;
            rc = getDisplayConfig(ref fillCount, paths);
            if (rc != 0)
            {
                return new OpResult(rc, "GetDisplayConfig(fill) failed (rc=" + rc + ")");
            }

            bool found = false;
            uint oldScaling = 0;
            for (int i = 0; i < (int)fillCount && i < n; i++)
            {
                IntPtr p = AddPtr(paths, i * 48);
                int targetCount = Marshal.ReadInt32(p, 8);
                IntPtr targets = Marshal.ReadIntPtr(p, 16);
                if (targets == IntPtr.Zero)
                {
                    targets = targetBases[i];
                }
                if (targetCount <= 0 || targets == IntPtr.Zero)
                {
                    continue;
                }
                for (int j = 0; j < targetCount; j++)
                {
                    IntPtr t = AddPtr(targets, j * 24);
                    uint id = ReadU32(t, 0);
                    IntPtr d = Marshal.ReadIntPtr(t, 8);
                    if (id != displayId || d == IntPtr.Zero)
                    {
                        continue;
                    }
                    found = true;
                    oldScaling = ReadU32(d, 8);
                    Marshal.WriteInt32(d, 8, unchecked((int)scaling));
                    if (sanitize)
                    {
                        Marshal.WriteInt32(t, 16, 0); // target_id
                        Marshal.WriteInt32(d, 12, 0); // refresh_rate_1k
                        Marshal.WriteInt32(d, 16, unchecked((int)(ReadU32(d, 16) & 3u))); // raw_reserved
                        Marshal.WriteInt32(d, 20, 0); // connector
                        Marshal.WriteInt32(d, 24, 0); // tv_format
                        Marshal.WriteInt32(d, 28, 0); // timing_override
                        Zero(AddPtr(d, 32), 96); // timing
                    }
                }
            }
            if (!found)
            {
                return new OpResult(-998, "display 0x" + displayId.ToString("X8") + " not found in live config");
            }
            if (sanitize)
            {
                for (int i = 0; i < (int)fillCount && i < n; i++)
                {
                    IntPtr sp = AddPtr(sources, i * 32);
                    Marshal.WriteInt32(sp, 12, 0); // color_format
                    Marshal.WriteInt32(sp, 24, 0); // spanning_orientation
                    Marshal.WriteInt32(sp, 28, unchecked((int)(ReadU32(sp, 28) & 3u)));
                    IntPtr pp = AddPtr(paths, i * 48);
                    Marshal.WriteInt32(pp, 32, unchecked((int)(ReadU32(pp, 32) & 1u)));
                    Marshal.WriteIntPtr(pp, 40, IntPtr.Zero); // os_adapter_luid
                }
            }

            rc = setDisplayConfig(fillCount, paths, flags);
            string label = "display 0x" + displayId.ToString("X8") + " scaling " + oldScaling + "->" + scaling
                + " sanitize=" + (sanitize ? "1" : "0") + " flags=0x" + flags.ToString("X");
            return new OpResult(rc, label + " rc=" + rc);
        }
        finally
        {
            foreach (IntPtr p in allocations)
            {
                Marshal.FreeHGlobal(p);
            }
        }
    }

    public OpResult RestartDisplayDriver()
    {
        if (restartDisplayDriver == null)
        {
            return new OpResult(-999, "NvAPI_RestartDisplayDriver unavailable");
        }
        int rc = restartDisplayDriver();
        return new OpResult(rc, "NvAPI_RestartDisplayDriver rc=" + rc);
    }

    public static void SendGraphicsResetHotkey()
    {
        // Win+Ctrl+Shift+B (left-hand keys): press all, release in reverse order.
        byte[] keys = new byte[] { 0x5B, 0xA2, 0xA0, 0x42 };
        try
        {
            for (int i = 0; i < keys.Length; i++)
            {
                keybd_event(keys[i], 0, 0, UIntPtr.Zero);
                Thread.Sleep(40);
            }
            Thread.Sleep(150);
        }
        finally
        {
            for (int i = keys.Length - 1; i >= 0; i--)
            {
                keybd_event(keys[i], 0, 2, UIntPtr.Zero);
                Thread.Sleep(40);
            }
        }
    }

    public static OpResult ToggleRefreshRate(string gdiName)
    {
        int structSize = Marshal.SizeOf(typeof(DEVMODEW));
        DEVMODEW current = new DEVMODEW();
        current.dmDeviceName = "";
        current.dmFormName = "";
        current.dmSize = (ushort)structSize;
        if (!EnumDisplaySettingsW(gdiName, 0xFFFFFFFFu, ref current))
        {
            return new OpResult(-1, "EnumDisplaySettings(current) failed for " + gdiName
                + " (err=" + Marshal.GetLastWin32Error() + ")");
        }
        uint origHz = current.dmDisplayFrequency;
        uint origW = current.dmPelsWidth;
        uint origH = current.dmPelsHeight;
        bool gotAlt = false;
        uint altHz = 0;
        for (uint i = 0; i < 512; i++)
        {
            DEVMODEW mode = new DEVMODEW();
            mode.dmDeviceName = "";
            mode.dmFormName = "";
            mode.dmSize = (ushort)structSize;
            if (!EnumDisplaySettingsW(gdiName, i, ref mode))
            {
                break;
            }
            if (mode.dmPelsWidth != origW || mode.dmPelsHeight != origH)
            {
                continue;
            }
            if (mode.dmDisplayFrequency == 0 || mode.dmDisplayFrequency == origHz)
            {
                continue;
            }
            if (mode.dmBitsPerPel != 0 && current.dmBitsPerPel != 0 && mode.dmBitsPerPel != current.dmBitsPerPel)
            {
                continue;
            }
            if (!gotAlt || mode.dmDisplayFrequency < altHz)
            {
                altHz = mode.dmDisplayFrequency;
                gotAlt = true;
            }
        }
        if (!gotAlt)
        {
            return new OpResult(-2, "no alternate refresh rate for " + gdiName + " at " + origW + "x" + origH);
        }
        string desc = gdiName + " " + origW + "x" + origH + " " + origHz + "Hz -> " + altHz + "Hz -> " + origHz + "Hz";
        const uint DM_DISPLAYFREQUENCY = 0x00400000;
        DEVMODEW alt = current;
        alt.dmDisplayFrequency = altHz;
        alt.dmFields = DM_DISPLAYFREQUENCY;
        alt.dmSize = (ushort)structSize;
        int rc = ChangeDisplaySettingsExW(gdiName, ref alt, IntPtr.Zero, 0, IntPtr.Zero);
        if (rc != 0)
        {
            return new OpResult(rc, desc + ": switch to alternate failed (DISP_CHANGE " + rc + ")");
        }
        Thread.Sleep(1200);
        DEVMODEW restore = current;
        restore.dmDisplayFrequency = origHz;
        restore.dmFields = DM_DISPLAYFREQUENCY;
        restore.dmSize = (ushort)structSize;
        int rc2 = ChangeDisplaySettingsExW(gdiName, ref restore, IntPtr.Zero, 0, IntPtr.Zero);
        if (rc2 != 0)
        {
            return new OpResult(rc2, desc + ": restore failed (DISP_CHANGE " + rc2 + ")");
        }
        Thread.Sleep(1500);
        return new OpResult(0, desc + " ok");
    }

    static IntPtr AddPtr(IntPtr p, int offset)
    {
        return IntPtr.Add(p, offset);
    }

    static string ScalingName(uint value)
    {
        switch (value)
        {
            case 0: return "DEFAULT";
            case 1: return "MONITOR/GPU_TO_CLOSEST";
            case 2: return "GPU_TO_NATIVE";
            case 3: return "GPU_SCANOUT/CENTERED";
            case 5: return "GPU_ASPECT_TO_NATIVE";
            case 6: return "GPU_ASPECT_TO_CLOSEST";
            case 7: return "GPU_SCANOUT_TO_CLOSEST";
            case 8: return "GPU_INTEGER";
            default: return "UNKNOWN";
        }
    }

    public void Dispose()
    {
        try
        {
            if (unload != null)
            {
                unload();
            }
        }
        finally
        {
            if (module != IntPtr.Zero)
            {
                FreeLibrary(module);
                module = IntPtr.Zero;
            }
        }
    }
}
'@

Add-Type -TypeDefinition $typeDefinition -Language CSharp

function Read-Snapshot {
    $result = @{}
    $path = Join-Path $env:APPDATA 'sim-display\nvapi-scaling.txt'
    if (-not (Test-Path $path)) {
        return [pscustomobject]@{ Path = $path; Exists = $false; Entries = $result }
    }
    Get-Content $path | ForEach-Object {
        $parts = @(($_ -split '\s+') | Where-Object { $_ -ne '' })
        if ($parts.Count -ge 5) {
            $id = [uint32]$parts[0]
            $entry = [pscustomobject]@{
                DisplayId = $id
                Width = [uint32]$parts[1]
                Height = [uint32]$parts[2]
                Freq = [uint32]$parts[3]
                Scaling = [uint32]$parts[4]
            }
            $result[$id] = $entry
        }
    }
    return [pscustomobject]@{ Path = $path; Exists = $true; Entries = $result }
}

function Test-ScalingHealthy {
    param($Diag, [uint32]$Id, [uint32]$Target)
    $live = $Diag.GetLiveScaling($Id)
    $caps = $Diag.GetCaps($Id)
    if (-not $caps.Ok) { return $false }
    if ([int64]$live -ne [int64]$Target) { return $false }
    if (-not $caps.Supports($Target)) { return $false }
    if ($caps.Version -eq 2 -and $caps.CurrentScaling -ne $Target) { return $false }
    return $true
}

function Invoke-ScalingSet {
    param($Diag, [uint32]$Id, [uint32]$Target)
    foreach ($sanitize in @($false, $true)) {
        $resV = $Diag.SetDisplayConfigScaling($Id, $Target, [bool]$sanitize, [uint32]1)
        Write-Host ("    SetDisplayConfig validate sanitize={0}: {1}" -f $sanitize, $resV.Info)
        if ($resV.Rc -ne 0) { continue }
        $resC = $Diag.SetDisplayConfigScaling($Id, $Target, [bool]$sanitize, [uint32]2)
        Write-Host ("    SetDisplayConfig commit sanitize={0}: {1}" -f $sanitize, $resC.Info)
        if ($resC.Rc -eq 0) {
            Start-Sleep -Milliseconds 500
            if ([int64]$Diag.GetLiveScaling($Id) -eq [int64]$Target) { return $true }
        }
    }
    return $false
}

$diag = New-Object NvScalingDiag
try {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    $isElevated = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    Write-Output "=== NVIDIA scaling diagnostic ==="
    Write-Output ("Elevated: {0}" -f $isElevated)
    $snapInfo = Read-Snapshot
    $snapshot = $snapInfo.Entries
    if ($snapInfo.Exists) {
        Write-Output "Snapshot: $($snapInfo.Path)"
        if ($snapshot.Count -eq 0) {
            Write-Output "  (empty)"
        }
        foreach ($entry in ($snapshot.Values | Sort-Object DisplayId)) {
            Write-Output ("  saved display 0x{0:X8}: {1}x{2}@{3}Hz scaling={4}" -f $entry.DisplayId, $entry.Width, $entry.Height, $entry.Freq, $entry.Scaling)
        }
    } else {
        Write-Output "Snapshot: $($snapInfo.Path) (not found)"
    }

    $ids = New-Object 'System.Collections.Generic.List[uint32]'
    $gdiById = @{}
    Add-Type -AssemblyName System.Windows.Forms
    Write-Output "Active GDI displays:"
    foreach ($screen in [System.Windows.Forms.Screen]::AllScreens) {
        try {
            $id = $diag.GetDisplayIdForGdi($screen.DeviceName)
            Write-Output ("  {0} -> 0x{1:X8}" -f $screen.DeviceName, $id)
            $gdiById[$id] = $screen.DeviceName
            if (-not $ids.Contains($id)) { $ids.Add($id) }
        } catch {
            Write-Output ("  {0} -> error: {1}" -f $screen.DeviceName, $_.Exception.Message)
        }
    }
    foreach ($id in $snapshot.Keys) {
        if (-not $ids.Contains($id)) { $ids.Add($id) }
    }
    if ($DisplayId -ne 0 -and -not $ids.Contains($DisplayId)) {
        $ids.Add($DisplayId)
    }

    Write-Output ""
    Write-Output "Per-display scaling caps:"
    foreach ($id in ($ids | Sort-Object)) {
        Write-Output ("display 0x{0:X8}" -f $id)
        $caps = $diag.GetCaps($id)
        $overrideCaps = $diag.GetOverrideCaps($id)
        Write-Output ("  " + $caps.Describe())
        Write-Output ("  " + $overrideCaps.Describe())
    }

    Write-Output ""
    Write-Output "Live display config:"
    Write-Output $diag.ReadDisplayConfig()

    # Keep shipped diagnostics read-only; experimental mutations are disabled.
    if ($false -and $TryFix) {
        Write-Output ""
        Write-Output "=== Trying non-admin scaling cap override ==="
        if ($DisplayId -eq 0) {
            Write-Output "-TryFix requires -DisplayId <display id from 'Per-display scaling caps' above>. Nothing changed."
        } else {
            $scaling = $PreferredScaling
            if ($scaling -eq 0 -and $snapshot.ContainsKey($DisplayId)) {
                $scaling = $snapshot[$DisplayId].Scaling
            }
            if ($scaling -eq 0) {
                Write-Output ("No saved scaling value for display 0x{0:X8}; pass -PreferredScaling 1 (Display/Monitor) or another NV_SCALING value." -f $DisplayId)
            } else {
                Write-Output ("SetScalingCapsOverride display 0x{0:X8} preferred={1} ..." -f $DisplayId, $scaling)
                $rc = $diag.TrySetOverride($DisplayId, $scaling)
                Write-Output ("  returned rc={0}" -f $rc)
                Start-Sleep -Milliseconds 700
                Write-Output ""
                Write-Output ("Caps after override attempt (display 0x{0:X8}):" -f $DisplayId)
                $caps = $diag.GetCaps($DisplayId)
                $overrideCaps = $diag.GetOverrideCaps($DisplayId)
                Write-Output ("  " + $caps.Describe())
                Write-Output ("  " + $overrideCaps.Describe())
                Write-Output ""
                Write-Output "Live display config after override attempt:"
                Write-Output $diag.ReadDisplayConfig()
            }
        }
    }

    if ($false -and $TryRestartDriver) {
        Write-Output ""
        Write-Output "=== Testing NvAPI_RestartDisplayDriver only ==="
        if (-not $isElevated) {
            Write-Output "Running without administrator rights (elevated=False)."
        } else {
            Write-Output "Running elevated (administrator). Use a normal PowerShell window to test non-admin behavior."
        }
        $restartTargets = @()
        foreach ($id in ($ids | Sort-Object)) {
            $target = [uint32]0
            if ($snapshot.ContainsKey($id)) {
                $target = [uint32]$snapshot[$id].Scaling
            } elseif ($DisplayId -ne 0 -and $id -eq $DisplayId -and $PreferredScaling -ne 0) {
                $target = [uint32]$PreferredScaling
            }
            if ($target -eq 0) { continue }
            if (-not (Test-ScalingHealthy -Diag $diag -Id $id -Target $target)) {
                $restartTargets += [pscustomobject]@{ Id = [uint32]$id; Target = [uint32]$target }
            }
        }
        if ($restartTargets.Count -eq 0) {
            Write-Output "Nothing to recover: live scaling and caps already match the snapshot."
        } else {
            foreach ($rt in $restartTargets) {
                $id = [uint32]$rt.Id
                $target = [uint32]$rt.Target
                Write-Output ""
                Write-Output ("Calling NvAPI_RestartDisplayDriver for display 0x{0:X8} (wanted scaling={1})..." -f $id, $target)
                $capsBefore = $diag.GetCaps($id)
                Write-Output ("  before: live={0}, caps: {1}" -f $diag.GetLiveScaling($id), $capsBefore.Describe())
                $res = $diag.RestartDisplayDriver()
                Write-Output ("  " + $res.Info)
                if ($res.Rc -ne 0) {
                    Write-Output "  RESULT: NvAPI_RestartDisplayDriver was rejected; caps state was not changed."
                    continue
                }
                Start-Sleep -Milliseconds 3000
                $capsNow = $diag.GetCaps($id)
                Write-Output ("  after: live={0}, caps: {1}" -f $diag.GetLiveScaling($id), $capsNow.Describe())
                if (Test-ScalingHealthy -Diag $diag -Id $id -Target $target) {
                    Write-Output "  RECOVERED by NvAPI_RestartDisplayDriver (live scaling already matched)."
                } elseif ($capsNow.Ok -and $capsNow.Supports($target)) {
                    $null = Invoke-ScalingSet -Diag $diag -Id $id -Target $target
                    if (Test-ScalingHealthy -Diag $diag -Id $id -Target $target) {
                        Write-Output "  RECOVERED by NvAPI_RestartDisplayDriver + SetDisplayConfig."
                    } else {
                        Write-Output "  RESTART CLEARED CAPS, but SetDisplayConfig did not restore live scaling."
                    }
                } else {
                    Write-Output "  RESULT: NvAPI_RestartDisplayDriver returned OK but caps stayed collapsed (likely needs elevation)."
                }
            }
        }
    }

    if ($false -and $TryRecover) {
        Write-Output ""
        Write-Output "=== Testing non-admin recovery candidates ==="
        $targets = @()
        foreach ($id in ($ids | Sort-Object)) {
            $target = [uint32]0
            if ($snapshot.ContainsKey($id)) {
                $target = [uint32]$snapshot[$id].Scaling
            } elseif ($DisplayId -ne 0 -and $id -eq $DisplayId -and $PreferredScaling -ne 0) {
                $target = [uint32]$PreferredScaling
            }
            if ($target -eq 0) { continue }
            $live = $diag.GetLiveScaling($id)
            $caps = $diag.GetCaps($id)
            $healthy = Test-ScalingHealthy -Diag $diag -Id $id -Target $target
            if (-not $healthy) {
                $targets += [pscustomobject]@{
                    Id = [uint32]$id
                    Target = [uint32]$target
                    Live = [int]$live
                    Caps = $caps
                }
            }
        }
        if ($targets.Count -eq 0) {
            Write-Output "Nothing to recover: live scaling and caps already match the snapshot."
        } else {
            foreach ($t in $targets) {
                $id = [uint32]$t.Id
                $target = [uint32]$t.Target
                $gdi = $null
                if ($gdiById.ContainsKey($id)) { $gdi = $gdiById[$id] }
                Write-Output ""
                Write-Output ("Recovering display 0x{0:X8}: wanted scaling={1}, live={2}, caps: {3}" -f $id, $target, $t.Live, $t.Caps.Describe())

                $recovered = $false

                # Candidate 1: NvAPI_DISP_SetScalingCapsOverride variants.
                if (-not $recovered) {
                    $variants = @(
                        [pscustomobject]@{ UseV1 = $false; Force = $true;  Label = 'v2 force-minimal' },
                        [pscustomobject]@{ UseV1 = $false; Force = $false; Label = 'v2 preserve' },
                        [pscustomobject]@{ UseV1 = $true;  Force = $true;  Label = 'v1 force-minimal' },
                        [pscustomobject]@{ UseV1 = $true;  Force = $false; Label = 'v1 preserve' }
                    )
                    foreach ($variant in $variants) {
                        if ($recovered) { break }
                        $res = $diag.TrySetOverrideCaps($id, $target, [bool]$variant.UseV1, [bool]$variant.Force)
                        Write-Output ("  [override {0}] {1}" -f $variant.Label, $res.Info)
                        if ($res.Rc -ne 0) { continue }
                        Start-Sleep -Milliseconds 400
                        $live = $diag.GetLiveScaling($id)
                        Write-Output ("    live scaling after override: {0}" -f $live)
                        if ([int64]$live -ne [int64]$target) {
                            $null = Invoke-ScalingSet -Diag $diag -Id $id -Target $target
                        }
                        $capsNow = $diag.GetCaps($id)
                        if (Test-ScalingHealthy -Diag $diag -Id $id -Target $target) {
                            Write-Output ("    RECOVERED by override {0}" -f $variant.Label)
                            $recovered = $true
                        } else {
                            Write-Output ("    caps after override: {0}" -f $capsNow.Describe())
                        }
                    }
                }

                # Candidate 2: SetDisplayConfig with extra driver/mode flags.
                if (-not $recovered) {
                    $extras = @(
                        [pscustomobject]@{ Flags = [uint32]0;  Label = 'none' },
                        [pscustomobject]@{ Flags = [uint32]4;  Label = 'DRIVER_RELOAD_ALLOWED' },
                        [pscustomobject]@{ Flags = [uint32]8;  Label = 'FORCE_MODE_ENUMERATION' },
                        [pscustomobject]@{ Flags = [uint32]12; Label = 'DRIVER_RELOAD_ALLOWED|FORCE_MODE_ENUMERATION' },
                        [pscustomobject]@{ Flags = [uint32]16; Label = 'FORCE_COMMIT_VIDPN' },
                        [pscustomobject]@{ Flags = [uint32]20; Label = 'DRIVER_RELOAD_ALLOWED|FORCE_COMMIT_VIDPN' }
                    )
                    foreach ($sanitize in @($false, $true)) {
                        if ($recovered) { break }
                        foreach ($extra in $extras) {
                            if ($recovered) { break }
                            $vflags = [uint32](1 -bor $extra.Flags)
                            $resV = $diag.SetDisplayConfigScaling($id, $target, [bool]$sanitize, $vflags)
                            Write-Output ("  [SetDisplayConfig validate/{0}] {1}" -f $extra.Label, $resV.Info)
                            if ($resV.Rc -ne 0) { continue }
                            $cflags = [uint32](2 -bor $extra.Flags)
                            $resC = $diag.SetDisplayConfigScaling($id, $target, [bool]$sanitize, $cflags)
                            Write-Output ("  [SetDisplayConfig commit/{0}] {1}" -f $extra.Label, $resC.Info)
                            if ($resC.Rc -ne 0) { continue }
                            Start-Sleep -Milliseconds 500
                            if (Test-ScalingHealthy -Diag $diag -Id $id -Target $target) {
                                Write-Output ("    RECOVERED by SetDisplayConfig sanitize={0} extra=0x{1:X}" -f $sanitize, $extra.Flags)
                                $recovered = $true
                            } else {
                                $capsNow = $diag.GetCaps($id)
                                Write-Output ("    live={0}, caps: {1}" -f $diag.GetLiveScaling($id), $capsNow.Describe())
                            }
                        }
                    }
                }

                # Candidate 3: toggle the display's refresh rate away and back.
                if (-not $recovered) {
                    if ([string]::IsNullOrEmpty($gdi)) {
                        Write-Output "  [refresh toggle] skipped: no active GDI device name for this display id"
                    } else {
                        $res = [NvScalingDiag]::ToggleRefreshRate($gdi)
                        Write-Output ("  [refresh toggle] " + $res.Info)
                        if ($res.Rc -eq 0) {
                            if (Test-ScalingHealthy -Diag $diag -Id $id -Target $target) {
                                Write-Output "    RECOVERED by refresh-rate toggle"
                                $recovered = $true
                            } else {
                                $capsNow = $diag.GetCaps($id)
                                Write-Output ("    live={0}, caps: {1}" -f $diag.GetLiveScaling($id), $capsNow.Describe())
                                if ($capsNow.Ok -and $capsNow.Supports($target)) {
                                    $null = Invoke-ScalingSet -Diag $diag -Id $id -Target $target
                                    if (Test-ScalingHealthy -Diag $diag -Id $id -Target $target) {
                                        Write-Output "    RECOVERED by refresh-rate toggle + SetDisplayConfig"
                                        $recovered = $true
                                    }
                                }
                            }
                        }
                    }
                }

                # Candidate 4: Win+Ctrl+Shift+B graphics driver reset hotkey.
                if (-not $recovered) {
                    Write-Output "  [Win+Ctrl+Shift+B] sending graphics reset hotkey..."
                    [NvScalingDiag]::SendGraphicsResetHotkey()
                    Start-Sleep -Milliseconds 3000
                    $capsNow = $diag.GetCaps($id)
                    Write-Output ("    live={0}, caps: {1}" -f $diag.GetLiveScaling($id), $capsNow.Describe())
                    if (Test-ScalingHealthy -Diag $diag -Id $id -Target $target) {
                        Write-Output "    RECOVERED by Win+Ctrl+Shift+B (no scaling write needed)"
                        $recovered = $true
                    } elseif ($capsNow.Ok -and $capsNow.Supports($target)) {
                        $null = Invoke-ScalingSet -Diag $diag -Id $id -Target $target
                        if (Test-ScalingHealthy -Diag $diag -Id $id -Target $target) {
                            Write-Output "    RECOVERED by Win+Ctrl+Shift+B + SetDisplayConfig"
                            $recovered = $true
                        }
                    }
                }

                # Candidate 5: NvAPI_RestartDisplayDriver.
                if (-not $recovered) {
                    $res = $diag.RestartDisplayDriver()
                    Write-Output ("  [RestartDisplayDriver] " + $res.Info)
                    if ($res.Rc -eq 0) {
                        Start-Sleep -Milliseconds 3000
                        $capsNow = $diag.GetCaps($id)
                        Write-Output ("    live={0}, caps: {1}" -f $diag.GetLiveScaling($id), $capsNow.Describe())
                        if (Test-ScalingHealthy -Diag $diag -Id $id -Target $target) {
                            Write-Output "    RECOVERED by NvAPI_RestartDisplayDriver (no scaling write needed)"
                            $recovered = $true
                        } elseif ($capsNow.Ok -and $capsNow.Supports($target)) {
                            $null = Invoke-ScalingSet -Diag $diag -Id $id -Target $target
                            if (Test-ScalingHealthy -Diag $diag -Id $id -Target $target) {
                                Write-Output "    RECOVERED by NvAPI_RestartDisplayDriver + SetDisplayConfig"
                                $recovered = $true
                            }
                        }
                    }
                }

                if (-not $recovered) {
                    Write-Output ("  RESULT: display 0x{0:X8} is still stuck; an elevated GPU adapter restart is still needed." -f $id)
                } else {
                    Write-Output ""
                    Write-Output "Live display config after recovery:"
                    Write-Output $diag.ReadDisplayConfig()
                }
            }
        }
    }
} finally {
    $diag.Dispose()
}
