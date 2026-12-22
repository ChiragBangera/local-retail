import java.util.Properties
import javax.inject.Inject

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

// The processors the Rust core is built for. Phones and the emulator on an Apple Silicon Mac
// are arm64-v8a; an emulator on an Intel computer also needs x86_64: -PrustAbis=arm64-v8a,x86_64.
val rustAbis = (findProperty("rustAbis") as String? ?: "arm64-v8a").split(",").map { it.trim() }

android {
    namespace = "localretail.phone"
    ndkVersion = "30.0.16248370"
    compileSdk {
        version = release(37) { minorApiLevel = 1 }
    }

    defaultConfig {
        // The same family as the PC app's identifier (in.localretail.desktop).
        applicationId = "in.localretail.owner"
        minSdk = 26
        targetSdk = 36
        versionCode = 4
        versionName = "1.1.2"
        ndk { abiFilters += rustAbis }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures { compose = true }
}

dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    implementation(libs.compose.icons)
    implementation(libs.compose.ui.tooling.preview)
    debugImplementation(libs.compose.ui.tooling)
    implementation(libs.activity.compose)
    implementation(libs.lifecycle.viewmodel.compose)
    implementation(libs.lifecycle.runtime.compose)
    implementation(libs.core.ktx)
    implementation(libs.coroutines.android)
    implementation("${libs.jna.get()}@aar")
    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.compose)
    implementation(libs.zxing.core)
    testImplementation("junit:junit:4.13.2")
}

/**
 * The Rust core (crates/phone), built with cargo-ndk for each processor, and its Kotlin bindings
 * written by UniFFI from the built library. Cargo decides what needs building, so this runs on
 * every build and takes a moment when nothing changed.
 */
abstract class BuildRust @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
    @get:Input abstract val abis: ListProperty<String>
    @get:Input abstract val profile: Property<String>
    @get:Input abstract val repo: Property<String>
    @get:Input abstract val sdk: Property<String>
    @get:Input abstract val cargo: Property<String>
    @get:OutputDirectory abstract val libs: DirectoryProperty
    @get:OutputDirectory abstract val kotlin: DirectoryProperty

    @TaskAction
    fun build() {
        val repo = File(repo.get())
        val dir = if (profile.get() == "dev") "debug" else profile.get()
        val targets = mapOf("arm64-v8a" to "aarch64-linux-android", "x86_64" to "x86_64-linux-android")
        for (abi in abis.get()) {
            exec.exec {
                workingDir = repo
                environment("ANDROID_HOME", sdk.get())
                if (profile.get() == "release") {
                    // Keep local paths out of Rust panic messages in the distributed APK.
                    val home = System.getProperty("user.home")
                    val flags = listOf("--remap-path-prefix=$home=/build", "--remap-path-prefix=$repo=/source")
                    environment("CARGO_ENCODED_RUSTFLAGS", flags.joinToString("\u001f"))
                }
                // UniFFI reads the symbol table before Android strips the packaged library.
                commandLine(cargo.get(), "ndk", "-t", abi, "-P", "26", "rustc", "-p", "retail_phone", "--lib", "--profile", profile.get(), "--", "-Cstrip=none")
            }
            repo.resolve("target/${targets.getValue(abi)}/$dir/libretail_phone.so")
                .copyTo(libs.get().asFile.resolve("$abi/libretail_phone.so"), overwrite = true)
        }
        exec.exec {
            workingDir = repo
            commandLine(
                cargo.get(), "run", "-q", "-p", "uniffi-bindgen", "--", "generate",
                "--library", libs.get().asFile.resolve("${abis.get().first()}/libretail_phone.so").path,
                "--language", "kotlin", "--out-dir", kotlin.get().asFile.path, "--no-format",
            )
        }
    }
}

val sdkDir: String = Properties().run {
    rootDir.resolve("local.properties").takeIf { it.exists() }?.reader()?.use { load(it) }
    getProperty("sdk.dir") ?: System.getenv("ANDROID_HOME") ?: ""
}
val cargoPath: String = File(System.getProperty("user.home"), ".cargo/bin/cargo").takeIf { it.exists() }?.path ?: "cargo"

androidComponents {
    onVariants { variant ->
        val name = variant.name.replaceFirstChar { it.uppercase() }
        val task = tasks.register<BuildRust>("buildRust$name") {
            abis.set(rustAbis)
            profile.set(if (variant.buildType == "release") "release" else "dev")
            repo.set(rootDir.resolve("../..").canonicalPath)
            sdk.set(sdkDir)
            cargo.set(cargoPath)
            outputs.upToDateWhen { false }
        }
        variant.sources.jniLibs?.addGeneratedSourceDirectory(task, BuildRust::libs)
        variant.sources.kotlin?.addGeneratedSourceDirectory(task, BuildRust::kotlin)
    }
}
