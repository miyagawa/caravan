# caravan: under a cooldown, a release whose upload date isn't known (MetaCPAN hasn't indexed a
# fresh upload yet, or can't be reached) counts as too new: caravan skips it for the newest
# older release with a known date, and says so. Without a cooldown it's used as is.
# The releases are a stand-in CPAN (Caravan::Test::Web): 1.0 dated 2010, 2.0 not on MetaCPAN,
# and no CHECKSUMS to date it by (cooldown_checksums.t has those).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;
use Caravan::Test::Web;

my $web = Caravan::Test::Web->new;
$web->release('Caravan-Test-Undated', '1.0');
$web->release('Caravan-Test-Undated', '2.0', undated => 1);
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

subtest 'caravan install' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Undated';\n");
    $app->run("install", "--cooldown", "1d");
    is $app->exit_code, 0, "install --cooldown" or diag $app->stdout, $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Undated-1\.0$/m, "the newest release with a known date";
    like $app->stderr, qr/^Skipping Caravan::Test::Undated 2\.0: its upload date isn't known yet \(cooldown 1d\)$/m, "says why";
    my @said = ($app->stdout . $app->stderr) =~ /upload date isn't known/g;
    is scalar(@said), 1, "once" or diag $app->stdout, $app->stderr;

    $app->run("list", "--outdated", "--cooldown", "1d");
    like $app->stdout, qr/^Caravan-Test-Undated 1\.0 -> 2\.0 +held back by the cooldown \(its upload date isn't known yet; cooldown 1d\)/m, "caravan list --outdated says why" or diag $app->stdout, $app->stderr;

    $app->dir->child('cpanfile.snapshot')->remove;
    $app->run("install");
    is $app->exit_code, 0, "install without a cooldown" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Undated-2\.0$/m, "no cooldown: the latest, dated or not";
};

subtest 'nothing with a known date qualifies' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Undated', '2.0';\n");
    $app->run("install", "--cooldown", "1d");
    isnt $app->exit_code, 0, "fails";
    like $app->stdout . $app->stderr, qr/cooldown \(1d\)/, "the error names the cooldown" or diag $app->stdout, $app->stderr;
    unlike $app->stdout . $app->stderr, qr/Successfully installed Caravan-Test-Undated-2\.0/, "2.0 isn't installed";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

subtest 'exempt' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Undated';\n");
    $app->run("install", "--cooldown", "1d", "--cooldown-exempt", "Caravan::Test::Undated");
    is $app->exit_code, 0, "install --cooldown-exempt" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Undated-2\.0$/m, "an exempt module takes the undated release";

    # an exemption names the module or its dist
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->run("install", "--cooldown", "1d", "--cooldown-exempt", "Caravan-Test-Undated");
    is $app->exit_code, 0, "install --cooldown-exempt DIST" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Undated-2\.0$/m, "the dist's name exempts its modules";
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->write_file('caravan.toml', "[install]\ncooldown = \"1d\"\ncooldown-exempt = [\"Caravan-Test-Undated\"]\n");
    $app->run("install");
    is $app->exit_code, 0, "caravan.toml's cooldown-exempt, a dist name" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Undated-2\.0$/m, "exempts it too";
    # exact names only
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->run("install", "--cooldown-exempt", "Caravan-Test");
    is $app->exit_code, 0, "a prefix of the dist's name" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Undated-1\.0$/m, "doesn't exempt it";

    # an entry that can't be a name is an error, not an exemption of nothing
    $app->write_file('caravan.toml', "[install]\ncooldown = \"1d\"\ncooldown-exempt = [\"Caravan-Test-Undated,Other\"]\n");
    $app->run("install");
    is $app->exit_code, 2, "a comma in a caravan.toml entry";
    like $app->stderr, qr{\S+/caravan\.toml:3: install\.cooldown-exempt entry "Caravan-Test-Undated,Other": give one module or dist name per entry}, "names the file, the key and the entry";
    $app->dir->child('caravan.toml')->remove;
    $app->run("install", "--cooldown", "1d", "--cooldown-exempt", "Caravan::Test::Undated Other");
    is $app->exit_code, 2, "a space in --cooldown-exempt";
    is $app->stderr, "error: --cooldown-exempt: 'Caravan::Test::Undated Other' isn't a module or dist name: separate names with commas (Foo,Bar)\n";
    {
        local $ENV{CARAVAN_COOLDOWN_EXEMPT} = "Caravan::Test::Undated Other";
        $app->run("install", "--cooldown", "1d");
    }
    is $app->exit_code, 2, "and in CARAVAN_COOLDOWN_EXEMPT";
    like $app->stderr, qr/^error: CARAVAN_COOLDOWN_EXEMPT: 'Caravan::Test::Undated Other' isn't a module or dist name/;
};

subtest 'caravan lib install' => sub {
    my $app = cli(clean => 1);
    $app->run("lib", "install", "-v", "-L", "lib", "--default-index", $mirror, "--cooldown", "1d", "Caravan::Test::Undated");
    is $app->exit_code, 0, "lib install --cooldown" or diag $app->stdout, $app->stderr;
    is installed_version($app->dir->child("lib"), "Caravan-Test-Undated"), "1.0", "the newest release with a known date";
    like $app->stdout . $app->stderr, qr/^Skipping Caravan-Test-Undated-2\.0 for Caravan::Test::Undated: its upload date isn't known yet \(cooldown 1d\); using Caravan-Test-Undated-1\.0$/m, "says why" or diag $app->stdout, $app->stderr;
};

# a DarkPAN's releases aren't on MetaCPAN: no date, and no cooldown for them, as before
subtest 'a DarkPAN' => sub {
    my $dark = Caravan::Test::Web->new;
    $dark->release('Caravan-Test-Undated', '2.0', undated => 1);
    my $app = cli(clean => 1);
    (my $darkpan = $dark->mirror) =~ s{/cpan\.metacpan\.org$}{/darkpan};
    rename "$dark->{dir}/cpan.metacpan.org", "$dark->{dir}/darkpan" or die $!;
    $app->write_cpanfile("mirror '$darkpan';\nrequires 'Caravan::Test::Undated';\n");
    $app->run("install", "--cooldown", "1d");
    is $app->exit_code, 0, "install --cooldown" or diag $app->stdout, $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-Undated-2\.0$/m, "the DarkPAN's release";
};

done_testing;
