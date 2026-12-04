# modules/refab-link reaches LinkToken.set/clear by name (RefabLinkModule.kt).
-keep class app.refab.pinnedhttp.LinkToken {
    public static void set(int, byte[]);
    public static void clear();
}
