// Runs the QR decoder's unit tests on a plain JVM, without the Android SDK:
//   gradle -p apps/mobile/modules/refab-qr-scan/jvm-test test
rootProject.name = "refab-qr-scan-jvm-test"

pluginManagement {
  repositories {
    gradlePluginPortal()
    mavenCentral()
  }
}

dependencyResolutionManagement {
  repositories {
    mavenCentral()
  }
}
