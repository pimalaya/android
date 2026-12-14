# pimalaya client: JNI-facing symbols R8 must not rename or remove.

# Native.listAddressbooks is matched by its fully-qualified name from Rust.
-keep class org.pimalaya.client.Native { *; }

# Transport.read / write / starttls / begin / settle / reset / pause are
# called only from native code, so R8 sees them as unused without this rule.
# The member specs must match the Java signatures exactly: a stale spec
# matches nothing, R8 strips the real methods, and every release-build network
# call dies at runtime with a JNI "method not found" (or, for begin / settle /
# reset, the connection eviction silently stops working; for pause, a
# throttled wait falls back to one no stop cuts).
-keep class org.pimalaya.client.Transport {
    int read(java.lang.String, byte[], int);
    void write(java.lang.String, byte[]);
    void starttls(java.lang.String);
    boolean begin(java.lang.String);
    void settle(java.lang.String);
    void reset(java.lang.String);
    boolean pause(long);
}

# OfflineDriver.serve is upcalled by the native offline engine on every
# coroutine yield; keeping the interface member keeps each live
# implementor's override with it, and the wildcard rule pins those
# overrides against removal.
-keep interface org.pimalaya.client.OfflineDriver { *; }
-keep class * implements org.pimalaya.client.OfflineDriver {
    java.lang.String serve(java.lang.String);
}

# PimdirIndex.Steps.serve is upcalled by the native search index on every
# round of SQL it sends index.db's owner, the same way.
-keep interface org.pimalaya.client.PimdirIndex$Steps { *; }
-keep class * implements org.pimalaya.client.PimdirIndex$Steps {
    java.lang.String serve(java.lang.String);
}
