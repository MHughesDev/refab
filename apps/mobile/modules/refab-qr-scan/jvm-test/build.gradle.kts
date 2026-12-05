// Compiles QrDecoder.kt (plain JVM + ZXing core; the Expo module itself needs
// Android) and runs ../android/src/test on the JVM, with its test images. The
// versions match the Android build (../android/build.gradle).
plugins {
  kotlin("jvm") version "2.2.0"
}

sourceSets {
  main {
    kotlin.srcDir("../android/src/main/java")
    kotlin.include("app/refab/qrscan/QrDecoder.kt")
  }
  test {
    kotlin.srcDir("../android/src/test/java")
    resources.srcDir("../android/src/test/resources")
  }
}

dependencies {
  implementation("com.google.zxing:core:3.5.4")
  testImplementation("junit:junit:4.13.2")
}

tasks.test {
  testLogging {
    events("passed", "failed")
    exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
  }
}
