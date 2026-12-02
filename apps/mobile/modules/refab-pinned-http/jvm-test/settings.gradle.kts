// Runs the pinned-TLS unit tests on a plain JVM, without the Android SDK:
//   gradle -p apps/mobile/modules/refab-pinned-http/jvm-test test
rootProject.name = "refab-pinned-http-jvm-test"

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
