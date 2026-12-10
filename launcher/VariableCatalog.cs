using System.Text.RegularExpressions;

namespace Victory.Launcher;

public static class VariableCatalog
{
    public const string FileName = "variables.txt";
    public static IReadOnlyList<VariableDefinition> Load(string installDirectory)
    {
        string path = Path.Combine(installDirectory, FileName);
        if (!File.Exists(path)) return [];
        var entries = new SortedDictionary<string, VariableDefinition>(StringComparer.Ordinal);
        var comments = new List<string>();
        int number = 0;
        foreach (string raw in File.ReadLines(path))
        {
            number++;
            string line = raw.Trim();
            if (line.Length == 0) { comments.Clear(); continue; }
            if (line.StartsWith('#')) { comments.Add(line[1..].Trim()); continue; }
            int split = line.IndexOf('=');
            string name = split < 0 ? line : line[..split].Trim();
            string value = split < 0 ? "" : line[(split + 1)..].Trim();
            try { ConfigurationStore.ValidateVariable(name, value); }
            catch (InvalidDataException error) { throw new InvalidDataException($"{FileName}, line {number}: {error.Message}", error); }
            entries[name] = new(name, value, string.Join(" ", comments));
            comments.Clear();
        }
        return entries.Values.ToArray();
    }
}
