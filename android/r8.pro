# R8 rules for release builds. Rust resolves JNI symbols and calls Java methods by name.
-keepattributes SourceFile,LineNumberTable

# Android instantiates manifest components by name, and Rust calls MarkviewActivity methods through JNI.
-keep class io.github.szdytom.markview.MarkviewActivity { *; }
-keep class io.github.szdytom.markview.ErrorActivity { *; }
-keep class io.github.szdytom.markview.ReaderProvider { *; }

# Rust throws this exception by name; JNI also resolves its (String) constructor.
-keep class io.github.szdytom.markview.MarkviewActivity$NativePanic { *; }

# Keep every native method's class and symbol name for future JNI entry points.
-keepclasseswithmembernames class * {
    native <methods>;
}
