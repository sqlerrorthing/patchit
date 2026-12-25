package svc;

import java.util.HashMap;
import java.util.Map;
import org.spongepowered.asm.service.IGlobalPropertyService;
import org.spongepowered.asm.service.IPropertyKey;

@SuppressWarnings("unchecked")
public class Properties implements IGlobalPropertyService {
    record Key(String name) implements IPropertyKey {}

    private static final Map<IPropertyKey, Object> MAP = new HashMap<>();

    public IPropertyKey resolveKey(String name) { return new Key(name); }
    public <T> T getProperty(IPropertyKey key) { return (T) MAP.get(key); }
    public void setProperty(IPropertyKey key, Object value) { MAP.put(key, value); }
    public <T> T getProperty(IPropertyKey key, T other) { return (T) MAP.getOrDefault(key, other); }
    public String getPropertyString(IPropertyKey key, String other) {
        return String.valueOf(getProperty(key, other));
    }
}
