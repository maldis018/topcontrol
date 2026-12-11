# R8 rules for the release build, on top of AGP's proguard-android-optimize.txt
# (which already keeps the names of native methods, and runtime annotations on
# whatever is kept). AndroidX, Compose, coroutines and kotlinx.serialization
# bring their own rules. What is left is what native code reaches by name:
# JNA, and the UniFFI bindings (dev.aldis.topcontrol.ffi) through JNA.
# android/scripts/check-r8-jna.py checks the release APK against these needs.

# libjnidispatch.so looks up JNA's own classes, fields and methods by name when
# it loads (FindClass, GetMethodID, GetFieldID on com/sun/jna/Native, Pointer,
# Structure, CallbackReference and others), and JNA's Java side finds more of
# itself by reflection, so none of it may be renamed or removed. All of JNA,
# subpackages included: about 200 KB of classes, and it rules out a field
# whose type R8 renamed. JNA's AAR ships no rules.
-keep class com.sun.jna.** { *; }
# JNA's desktop-only AWT support, never loaded on Android.
-dontwarn java.awt.**

# JNA reads a Structure's fields by reflection, by the names its
# @Structure.FieldOrder annotation lists, and creates by-value structures
# through their public no-arg constructor. R8 sees the fields written but never
# read and would remove or rename them. The -keep line is what keeps the
# @FieldOrder annotation: R8 drops the annotations of a class no rule keeps.
# allowobfuscation and allowshrinking: the class name doesn't matter, and an
# unused class may go.
-keep,allowobfuscation,allowshrinking class * extends com.sun.jna.Structure
-keepclassmembers class * extends com.sun.jna.Structure {
    public <fields>;
    public <init>();
}

# Rust calls back into Kotlin (the ReportSink and DeviceListener vtables, the
# handle free and clone functions) through JNA, which invokes the callback
# interface's one method, named callback, by reflection. No Kotlin code calls
# it, so R8 would remove it from the interfaces and their implementations.
-keepclassmembers class * extends com.sun.jna.Callback {
    *** callback(...);
}
