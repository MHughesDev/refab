// Compiles PinnedTls.kt (plain JVM + OkHttp; the Expo module itself needs
// Android) and runs ../android/src/test on the JVM. The versions match the
// Android build (../android/build.gradle) and React Native's OkHttp and Kotlin.
plugins {
  kotlin("jvm") version "2.2.0"
}

sourceSets {
  main {
    kotlin.srcDir("../android/src/main/java")
    kotlin.include("app/refab/pinnedhttp/PinnedTls.kt")
  }
  test {
    kotlin.srcDir("../android/src/test/java")
  }
}

dependencies {
  implementation("com.squareup.okhttp3:okhttp:4.9.2")
  testImplementation("junit:junit:4.13.2")
  testImplementation("com.squareup.okhttp3:mockwebserver:4.9.2")
  testImplementation("com.squareup.okhttp3:okhttp-tls:4.9.2")
}

tasks.test {
  testLogging {
    events("passed", "failed")
    exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
  }
}
