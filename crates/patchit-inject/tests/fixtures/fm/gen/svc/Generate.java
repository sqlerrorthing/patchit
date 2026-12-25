package svc;

import com.llamalad7.mixinextras.MixinExtrasBootstrap;
import java.nio.file.Files;
import java.nio.file.Path;
import org.spongepowered.asm.launch.MixinBootstrap;
import org.spongepowered.asm.mixin.MixinEnvironment;
import org.spongepowered.asm.mixin.Mixins;
import org.spongepowered.asm.service.MixinService;

/** Writes fm.Shop as it is after mix.ShopMixin was applied. */
public class Generate {
    public static void main(String[] args) throws Exception {
        MixinBootstrap.init();
        Mixins.addConfiguration("gen.mixins.json");
        var phase = MixinEnvironment.class.getDeclaredMethod("gotoPhase", MixinEnvironment.Phase.class);
        phase.setAccessible(true);
        phase.invoke(null, MixinEnvironment.Phase.INIT);
        phase.invoke(null, MixinEnvironment.Phase.DEFAULT);
        var service = (Service) MixinService.getService();
        var transformer = service.transformer();
        MixinExtrasBootstrap.init();
        byte[] in = service.getResourceAsStream("fm/Shop.class").readAllBytes();
        var env = MixinEnvironment.getEnvironment(MixinEnvironment.Phase.DEFAULT);
        Files.write(Path.of(args[0]), transformer.transformClass(env, "fm.Shop", in));
    }
}
