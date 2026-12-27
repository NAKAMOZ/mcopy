# Verify that the manifest will install under the same package family as the
# registered Partner Center product. The COM server also uses that family.
if ('McopyStoreIdentity' -as [type]) { return }
Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
using System.Security.Principal;
public static class McopyStoreIdentity {
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
    struct PackageId {
        public uint reserved, architecture;
        public ulong version;
        public string name, publisher, resourceId, publisherId;
    }
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true)]
    static extern int PackageFamilyNameFromId(ref PackageId id, ref uint len, StringBuilder name);
    [DllImport("userenv.dll", CharSet=CharSet.Unicode, ExactSpelling=true)]
    static extern int DeriveAppContainerSidFromAppContainerName(string name, out IntPtr sid);
    [DllImport("advapi32.dll")]
    static extern IntPtr FreeSid(IntPtr sid);
    public static string[] Read(string name, string publisher) {
        var id = new PackageId { name = name, publisher = publisher, architecture = 9 };
        uint n = 128;
        var result = new StringBuilder((int)n);
        int error = PackageFamilyNameFromId(ref id, ref n, result);
        if(error != 0) throw new System.ComponentModel.Win32Exception(error);
        IntPtr sid;
        Marshal.ThrowExceptionForHR(DeriveAppContainerSidFromAppContainerName(result.ToString(), out sid));
        try { return new string[]{result.ToString(), new SecurityIdentifier(sid).Value}; }
        finally {FreeSid(sid);}
    }
}
'@
