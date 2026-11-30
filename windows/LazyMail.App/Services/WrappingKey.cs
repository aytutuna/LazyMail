using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using uniffi.lazymail_core;

namespace LazyMail;

interface IKeyVault
{
    byte[]? Read();
    void Write(byte[] blob);
}

// The key is stored under the signed-in Windows user, as a generic credential.
sealed class CredentialVault(string target) : IKeyVault
{
    const uint TypeGeneric = 1;
    const uint PersistLocalMachine = 2;
    const int NotFound = 1168;

    public byte[]? Read()
    {
        if (!CredReadW(target, TypeGeneric, 0, out var ptr))
        {
            var error = Marshal.GetLastWin32Error();
            if (error == NotFound) return null;
            throw new Win32Exception(error);
        }
        try
        {
            var credential = Marshal.PtrToStructure<Credential>(ptr);
            var blob = new byte[credential.CredentialBlobSize];
            Marshal.Copy(credential.CredentialBlob, blob, 0, blob.Length);
            return blob;
        }
        finally
        {
            CredFree(ptr);
        }
    }

    public void Write(byte[] blob)
    {
        var handle = GCHandle.Alloc(blob, GCHandleType.Pinned);
        try
        {
            var credential = new Credential
            {
                Type = TypeGeneric,
                TargetName = target,
                CredentialBlobSize = (uint)blob.Length,
                CredentialBlob = handle.AddrOfPinnedObject(),
                Persist = PersistLocalMachine,
                UserName = Environment.UserName,
            };
            if (!CredWriteW(ref credential, 0)) throw new Win32Exception(Marshal.GetLastWin32Error());
        }
        finally
        {
            handle.Free();
        }
    }

    public void Delete()
    {
        if (!CredDeleteW(target, TypeGeneric, 0) && Marshal.GetLastWin32Error() != NotFound)
            throw new Win32Exception(Marshal.GetLastWin32Error());
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Credential
    {
        public uint Flags;
        public uint Type;
        public string TargetName;
        public string? Comment;
        public long LastWritten;
        public uint CredentialBlobSize;
        public IntPtr CredentialBlob;
        public uint Persist;
        public uint AttributeCount;
        public IntPtr Attributes;
        public string? TargetAlias;
        public string? UserName;
    }

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CredReadW(string target, uint type, uint flags, out IntPtr credential);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CredWriteW(ref Credential credential, uint flags);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CredDeleteW(string target, uint type, uint flags);

    [DllImport("advapi32.dll")]
    static extern void CredFree(IntPtr buffer);
}

sealed class LostKeyException(string message) : Exception(message);

// One random key per device. The vault holds it protected with DPAPI; the core hands over
// its secrets to be sealed with it, and the name each was sealed for is authenticated too.
sealed class DeviceKey : WrappingKey
{
    const int KeySize = 32;
    const int NonceSize = 12;
    const int TagSize = 16;

    readonly byte[] key;

    DeviceKey(byte[] key) => this.key = key;

    // A missing or unreadable key is only replaced while there is nothing it could have sealed.
    public static DeviceKey Open(IKeyVault vault, bool dataExists)
    {
        var blob = vault.Read();
        if (blob is not null)
        {
            try
            {
                var key = ProtectedData.Unprotect(blob, null, DataProtectionScope.CurrentUser);
                if (key.Length == KeySize) return new DeviceKey(key);
            }
            catch (CryptographicException)
            {
            }
            if (dataExists)
                throw new LostKeyException("The device key cannot be read but the mail data is still here.");
        }
        else if (dataExists)
        {
            throw new LostKeyException("The device key is gone but the mail data is still here.");
        }
        var fresh = RandomNumberGenerator.GetBytes(KeySize);
        vault.Write(ProtectedData.Protect(fresh, null, DataProtectionScope.CurrentUser));
        return new DeviceKey(fresh);
    }

    public byte[] Wrap(byte[] aad, byte[] plain)
    {
        var output = new byte[NonceSize + TagSize + plain.Length];
        var nonce = output.AsSpan(0, NonceSize);
        RandomNumberGenerator.Fill(nonce);
        using var aes = new AesGcm(key, TagSize);
        aes.Encrypt(nonce, plain, output.AsSpan(NonceSize + TagSize), output.AsSpan(NonceSize, TagSize), aad);
        return output;
    }

    public byte[] Unwrap(byte[] aad, byte[] wrapped)
    {
        if (wrapped.Length < NonceSize + TagSize)
            throw new KeyException.Unavailable("the wrapped data is too short");
        var plain = new byte[wrapped.Length - NonceSize - TagSize];
        try
        {
            using var aes = new AesGcm(key, TagSize);
            aes.Decrypt(wrapped.AsSpan(0, NonceSize), wrapped.AsSpan(NonceSize + TagSize), wrapped.AsSpan(NonceSize, TagSize), plain, aad);
        }
        catch (CryptographicException)
        {
            throw new KeyException.Unavailable("the wrapped data does not open");
        }
        return plain;
    }
}
