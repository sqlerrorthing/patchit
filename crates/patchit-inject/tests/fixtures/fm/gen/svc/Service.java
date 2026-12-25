package svc;

import java.io.IOException;
import java.io.InputStream;
import java.net.URL;
import java.util.Collection;
import java.util.List;
import org.objectweb.asm.ClassReader;
import org.objectweb.asm.tree.ClassNode;
import org.spongepowered.asm.launch.platform.container.ContainerHandleVirtual;
import org.spongepowered.asm.launch.platform.container.IContainerHandle;
import org.spongepowered.asm.mixin.transformer.IMixinTransformer;
import org.spongepowered.asm.mixin.transformer.IMixinTransformerFactory;
import org.spongepowered.asm.service.*;

/** The least that Mixin needs to run outside a mod loader. */
public class Service extends MixinServiceAbstract implements IClassProvider, IClassBytecodeProvider {
    public String getName() { return "gen"; }
    public boolean isValid() { return true; }
    public IClassProvider getClassProvider() { return this; }
    public IClassBytecodeProvider getBytecodeProvider() { return this; }
    public ITransformerProvider getTransformerProvider() { return null; }
    public IClassTracker getClassTracker() { return null; }
    public IMixinAuditTrail getAuditTrail() { return null; }
    public Collection<String> getPlatformAgents() {
        return List.of("org.spongepowered.asm.launch.platform.MixinPlatformAgentDefault");
    }
    public IContainerHandle getPrimaryContainer() { return new ContainerHandleVirtual("gen"); }
    public InputStream getResourceAsStream(String name) {
        return Service.class.getClassLoader().getResourceAsStream(name);
    }
    public URL[] getClassPath() { return new URL[0]; }
    public Class<?> findClass(String name) throws ClassNotFoundException { return Class.forName(name); }
    public Class<?> findClass(String name, boolean init) throws ClassNotFoundException {
        return Class.forName(name, init, Service.class.getClassLoader());
    }
    public Class<?> findAgentClass(String name, boolean init) throws ClassNotFoundException {
        return findClass(name, init);
    }
    public ClassNode getClassNode(String name) throws ClassNotFoundException, IOException {
        return getClassNode(name, true);
    }
    public ClassNode getClassNode(String name, boolean run) throws ClassNotFoundException, IOException {
        return getClassNode(name, run, 0);
    }
    public ClassNode getClassNode(String name, boolean run, int flags)
            throws ClassNotFoundException, IOException {
        try (InputStream in = getResourceAsStream(name.replace('.', '/') + ".class")) {
            if (in == null) throw new ClassNotFoundException(name);
            ClassNode c = new ClassNode();
            new ClassReader(in.readAllBytes()).accept(c, flags);
            return c;
        }
    }
    IMixinTransformer transformer() {
        return getInternal(IMixinTransformerFactory.class).createTransformer();
    }
}
