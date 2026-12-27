// Windows PowerShell 5.1 helper. Keep the source compatible with its C# compiler.
// Names are data from the bounded header, never PowerShell expressions.
using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using Microsoft.Win32.SafeHandles;

public static class MedousaTransfer {
    const long Limit = 512L * 1024 * 1024;
    const uint OpenReparsePoint = 0x00200000, BackupSemantics = 0x02000000;
    const uint Read = 0x80000000, Write = 0x40000000, Delete = 0x10000;
    const uint OpenExisting = 3, CreateNew = 1;
    public static bool Published { get; private set; }

    [StructLayout(LayoutKind.Sequential)]
    struct Info {
        public uint Attributes;
        public System.Runtime.InteropServices.ComTypes.FILETIME Created, Accessed, Written;
        public uint Volume, SizeHigh, SizeLow, Links, IndexHigh, IndexLow;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct Security {
        public int Size;
        public IntPtr Descriptor;
        public int Inherit;
    }
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true)]
    static extern SafeFileHandle CreateFileW(string name, uint access, FileShare share,
        IntPtr security, uint mode, uint flags, IntPtr template);
    [DllImport("kernel32.dll")]
    static extern bool GetFileInformationByHandle(SafeFileHandle file, out Info info);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true)]
    static extern uint GetFinalPathNameByHandleW(SafeFileHandle file, StringBuilder path, uint length, uint flags);
    [DllImport("kernel32.dll")]
    static extern bool SetFileInformationByHandle(SafeFileHandle file, int kind, byte[] buffer, uint length);

    static void Require(bool condition) {
        if (!condition) throw new IOException();
    }

    static bool Trusted(SecurityIdentifier sid) {
        return sid.Equals(WindowsIdentity.GetCurrent().User) ||
            sid.IsWellKnown(WellKnownSidType.LocalSystemSid) ||
            sid.IsWellKnown(WellKnownSidType.BuiltinAdministratorsSid) ||
            sid.Value == "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"; // TrustedInstaller
    }

    // For path rules, require trusted control of each existing component.
    // Ancestors may allow creating siblings, but not changing the held path.
    static void CheckDirectory(string path, bool parent) {
        var security = new DirectoryInfo(path).GetAccessControl();
        Require(Trusted((SecurityIdentifier)security.GetOwner(typeof(SecurityIdentifier))));
        var risky = FileSystemRights.ChangePermissions | FileSystemRights.TakeOwnership |
            FileSystemRights.Delete | FileSystemRights.DeleteSubdirectoriesAndFiles |
            FileSystemRights.WriteAttributes | FileSystemRights.WriteExtendedAttributes;
        if (parent) risky |= FileSystemRights.CreateFiles | FileSystemRights.CreateDirectories;
        var acl = new RawSecurityDescriptor(security.GetSecurityDescriptorBinaryForm(), 0);
        Require(acl.DiscretionaryAcl != null);
        foreach (GenericAce entry in acl.DiscretionaryAcl) {
            if ((entry.AceFlags & AceFlags.InheritOnly) != 0) continue;
            var rule = entry as QualifiedAce;
            Require(rule != null);
            if (rule.AceQualifier == AceQualifier.AccessAllowed &&
                (rule.AccessMask & ((int)risky | 0x50000000)) != 0)
                Require(Trusted(rule.SecurityIdentifier));
        }
    }

    // Pin every ancestor without delete sharing, reject junctions and aliases,
    // and read only a single-link file held against modification or replacement.
    static SafeFileHandle Open(string path, bool directory) {
        SafeFileHandle h = CreateFileW(path, directory ? 0x80u : Read,
            directory ? FileShare.ReadWrite : FileShare.Read, IntPtr.Zero, OpenExisting,
            OpenReparsePoint | (directory ? BackupSemantics : 0), IntPtr.Zero);
        try {
            Info i;
            Require(!h.IsInvalid);
            Require(GetFileInformationByHandle(h, out i));
            Require((i.Attributes & (uint)FileAttributes.ReparsePoint) == 0);
            Require(((i.Attributes & (uint)FileAttributes.Directory) != 0) == directory);
            Require(directory || i.Links == 1);
            var final = new StringBuilder(2048);
            uint n = GetFinalPathNameByHandleW(h, final, (uint)final.Capacity, 0);
            Require(n > 0 && n < final.Capacity &&
                String.Equals(final.ToString(), @"\\?\" + path, StringComparison.OrdinalIgnoreCase));
            return h;
        } catch { h.Dispose(); throw; }
    }

    // Supply a protected owner-only DACL at creation, before writing any bytes.
    static SafeFileHandle Stage(string path) {
        var sid = WindowsIdentity.GetCurrent().User.Value;
        var acl = new RawSecurityDescriptor("D:P(A;;FA;;;" + sid + ")");
        byte[] bytes = new byte[acl.BinaryLength];
        acl.GetBinaryForm(bytes, 0);
        int size = Marshal.SizeOf(typeof(Security));
        var p = Marshal.AllocHGlobal(size + bytes.Length);
        try {
            var attrs = new Security { Size = size, Descriptor = IntPtr.Add(p, size) };
            Marshal.Copy(bytes, 0, attrs.Descriptor, bytes.Length);
            Marshal.StructureToPtr(attrs, p, false);
            var h = CreateFileW(path, Write | Delete, FileShare.None, p, CreateNew,
                                OpenReparsePoint, IntPtr.Zero);
            Require(!h.IsInvalid);
            return h;
        } finally { Marshal.FreeHGlobal(p); }
    }

    static void Upload(Stream source, string parent, string path, long size, string hash, Action progress) {
        Require(size >= 0 && size <= Limit);
        var name = Path.Combine(parent, ".medousa-transfer-" + Guid.NewGuid().ToString("N"));
        using (var h = Stage(name))
        using (var output = new FileStream(h, FileAccess.Write))
        using (var sha = SHA256.Create()) {
            try {
                // FileDispositionInfo on the exclusive handle makes Windows
                // discard the stage even if the watchdog exits during a read.
                Require(SetFileInformationByHandle(h, 4, BitConverter.GetBytes(1), 4));
                byte[] chunk = new byte[65536];
                while (size > 0) {
                    int n = source.Read(chunk, 0, (int)Math.Min(chunk.Length, size));
                    Require(n > 0);
                    sha.TransformBlock(chunk, 0, n, chunk, 0);
                    output.Write(chunk, 0, n);
                    size -= n;
                    progress();
                }
                Require(source.ReadByte() == -1);
                sha.TransformFinalBlock(chunk, 0, 0);
                Require(Hex(sha.Hash) == hash);
                output.Flush(true);
                // FILE_RENAME_INFO, ReplaceIfExists=false, RootDirectory=NULL.
                // Rename the held file on the same volume, never reopen by name.
                byte[] target = Encoding.Unicode.GetBytes(path);
                int offset = 2 * IntPtr.Size;
                byte[] info = new byte[offset + 4 + target.Length + 2];
                BitConverter.GetBytes(target.Length).CopyTo(info, offset);
                target.CopyTo(info, offset + 4);
                progress();
                Require(SetFileInformationByHandle(h, 4, BitConverter.GetBytes(0), 4));
                Require(SetFileInformationByHandle(h, 3, info, (uint)info.Length));
                Published = true;
            } finally {
                if (!Published) SetFileInformationByHandle(h, 4, BitConverter.GetBytes(1), 4);
            }
        }
    }

    static string Hex(byte[] bytes) {
        return BitConverter.ToString(bytes).Replace("-", "").ToLowerInvariant();
    }

    public static void Run(Stream src, Stream dst, string path, string direction, long size, string hash, bool restricted, Action progress) {
        progress();
        path = path.Replace('/', '\\');
        Require(path.Length > 3 && path[1] == ':' && path[2] == '\\' && Char.IsLetter(path[0]));
        Require(new DriveInfo(path.Substring(0, 3)).DriveType == DriveType.Fixed);
        var parts = path.Substring(3).Split('\\');
        var held = new Stack<SafeFileHandle>();
        try {
            string parent = path.Substring(0, 3);
            for (int index = 0; index < parts.Length; index++) {
                string part = parts[index];
                Require(part.Length != 0 && !part.EndsWith(".") && !part.EndsWith(" ") &&
                        part.IndexOfAny(Path.GetInvalidFileNameChars()) == -1);
                held.Push(Open(parent, true));
                if (restricted) CheckDirectory(parent, index == parts.Length - 1);
                parent = Path.Combine(parent, part);
            }
            byte[] ok = new byte[] {79, 75, 10};
            if (direction == "upload") {
                Upload(src, Path.GetDirectoryName(path), path, size, hash, progress);
                dst.Write(ok, 0, 3);
            } else {
                Require(direction == "download");
                using (var h = Open(path, false))
                using (var file = new FileStream(h, FileAccess.Read))
                using (var sha = SHA256.Create()) {
                    Require(file.Length <= Limit);
                    byte[] chunk = new byte[65536];
                    int n;
                    while ((n = file.Read(chunk, 0, chunk.Length)) > 0) {
                        sha.TransformBlock(chunk, 0, n, chunk, 0);
                        progress();
                    }
                    sha.TransformFinalBlock(chunk, 0, 0);
                    string digest = Hex(sha.Hash);
                    Require(size == -1 || (file.Length == size && hash == digest));
                    file.Position = 0;
                    dst.Write(ok, 0, 3);
                    byte[] length = BitConverter.GetBytes(file.Length);
                    if (BitConverter.IsLittleEndian) Array.Reverse(length);
                    dst.Write(length, 0, 8);
                    dst.Write(Encoding.ASCII.GetBytes(digest), 0, 64);
                    while ((n = file.Read(chunk, 0, chunk.Length)) > 0) {
                        dst.Write(chunk, 0, n);
                        progress();
                    }
                }
            }
            dst.Flush();
        } finally { while (held.Count > 0) held.Pop().Dispose(); }
    }
}
