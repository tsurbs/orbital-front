# Preserve JNI classes and static/native signatures looked up during JNI_OnLoad.
-keep class com.theourban.orbitalfront.HttpWsBridge {
    public static void httpGet(int, java.lang.String);
    public static void httpPost(int, java.lang.String, java.lang.String);
    public static void wsConnect(int, java.lang.String);
    public static void wsSend(int, byte[]);
    public static void wsClose(int);
    *;
}

-keep class com.theourban.orbitalfront.NativeBridge {
    native <methods>;
    *;
}

-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}
