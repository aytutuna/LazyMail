using System.Security.Cryptography;
using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class DeviceKeyTests
{
    sealed class MemoryVault : IKeyVault
    {
        public byte[]? Blob;
        public int Writes;

        public byte[]? Read() => Blob;

        public void Write(byte[] blob)
        {
            Blob = blob;
            Writes++;
        }
    }

    static byte[] Bytes(string text) => System.Text.Encoding.UTF8.GetBytes(text);

    [Fact]
    public void WrapsAndUnwraps()
    {
        var key = DeviceKey.Open(new MemoryVault(), dataExists: false);
        var wrapped = key.Wrap(Bytes("password:a"), Bytes("secret"));
        Assert.Equal(Bytes("secret"), key.Unwrap(Bytes("password:a"), wrapped));
        Assert.NotEqual(wrapped, key.Wrap(Bytes("password:a"), Bytes("secret")));
    }

    [Fact]
    public void RefusesAnotherName()
    {
        var key = DeviceKey.Open(new MemoryVault(), dataExists: false);
        var wrapped = key.Wrap(Bytes("password:a"), Bytes("secret"));
        Assert.Throws<KeyException.Unavailable>(() => key.Unwrap(Bytes("password:b"), wrapped));
    }

    [Fact]
    public void RefusesChangedOrShortData()
    {
        var key = DeviceKey.Open(new MemoryVault(), dataExists: false);
        var wrapped = key.Wrap(Bytes("n"), Bytes("secret"));
        wrapped[^1] ^= 1;
        Assert.Throws<KeyException.Unavailable>(() => key.Unwrap(Bytes("n"), wrapped));
        Assert.Throws<KeyException.Unavailable>(() => key.Unwrap(Bytes("n"), new byte[5]));
    }

    [Fact]
    public void KeepsTheSameKeyAcrossOpens()
    {
        var vault = new MemoryVault();
        var wrapped = DeviceKey.Open(vault, false).Wrap(Bytes("n"), Bytes("secret"));
        var again = DeviceKey.Open(vault, dataExists: true);
        Assert.Equal(Bytes("secret"), again.Unwrap(Bytes("n"), wrapped));
        Assert.Equal(1, vault.Writes);
    }

    [Fact]
    public void StoresTheKeyProtectedByDpapi()
    {
        var vault = new MemoryVault();
        DeviceKey.Open(vault, false);
        var raw = ProtectedData.Unprotect(vault.Blob!, null, DataProtectionScope.CurrentUser);
        Assert.Equal(32, raw.Length);
        Assert.NotEqual(raw, vault.Blob);
    }

    [Fact]
    public void StopsWhenTheStoredBlobChanged()
    {
        var vault = new MemoryVault();
        DeviceKey.Open(vault, false);
        vault.Blob![^2] ^= 1;
        Assert.Throws<LostKeyException>(() => DeviceKey.Open(vault, dataExists: true));
        Assert.Equal(1, vault.Writes);
    }

    [Fact]
    public void ReplacesAnUnreadableKeyWhenThereIsNoData()
    {
        var vault = new MemoryVault();
        DeviceKey.Open(vault, false);
        vault.Blob![^2] ^= 1;
        var broken = vault.Blob;
        DeviceKey.Open(vault, dataExists: false);
        Assert.NotEqual(broken, vault.Blob);
        Assert.Equal(2, vault.Writes);
        DeviceKey.Open(vault, dataExists: true);
    }

    [Fact]
    public void StopsWhenTheKeyIsGoneButDataIsStill()
    {
        var vault = new MemoryVault();
        Assert.Throws<LostKeyException>(() => DeviceKey.Open(vault, dataExists: true));
        Assert.Equal(0, vault.Writes);
        Assert.Null(vault.Blob);
    }

    [Fact]
    public void CredentialManagerKeepsTheBlob()
    {
        var vault = new CredentialVault("Alazy-test:" + Guid.NewGuid());
        try
        {
            Assert.Null(vault.Read());
            vault.Write([1, 2, 3, 250]);
            Assert.Equal(new byte[] { 1, 2, 3, 250 }, vault.Read());
        }
        finally
        {
            vault.Delete();
        }
        Assert.Null(vault.Read());
    }
}
