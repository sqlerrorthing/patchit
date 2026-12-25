package svc;

import org.spongepowered.asm.service.IMixinServiceBootstrap;

public class Bootstrap implements IMixinServiceBootstrap {
    public String getName() { return "gen"; }
    public String getServiceClassName() { return "svc.Service"; }
    public void bootstrap() {}
}
