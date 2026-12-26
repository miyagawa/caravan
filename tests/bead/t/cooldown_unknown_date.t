# bead: under a cooldown, a release whose upload date isn't known (MetaCPAN hasn't indexed a
# fresh upload yet, or can't be reached) counts as too new: bead skips it for the newest
# older release with a known date, and says so. Without a cooldown it's used as is.
# The releases are a stand-in CPAN (Bead::Test::Web): 1.0 dated 2010, 2.0 not on MetaCPAN,
# and no CHECKSUMS to date it by (cooldown_checksums.t has those).
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Bead::Test::Web;

my $bead = Bead::Test::bead_bin();
my $web = Bead::Test::Web->new;
$web->release('Bead-Test-Undated', '1.0');
$web->release('Bead-Test-Undated', '2.0', undated => 1);
local $ENV{BEAD_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

subtest 'bead install' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Undated';\n");
    $app->cmd($bead, "install", "--cooldown", "1d");
    is $app->exit_code, 0, "install --cooldown" or diag $app->stdout, $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Undated-1\.0$/m, "the newest release with a known date";
    like $app->stderr, qr/^Skipping Bead::Test::Undated 2\.0: its upload date isn't known yet \(cooldown 1d\)$/m, "says why";
    my @said = ($app->stdout . $app->stderr) =~ /upload date isn't known/g;
    is scalar(@said), 1, "once" or diag $app->stdout, $app->stderr;

    $app->cmd($bead, "list", "--outdated", "--cooldown", "1d");
    like $app->stdout, qr/^Bead-Test-Undated 1\.0 -> 2\.0 +held back by the cooldown \(its upload date isn't known yet; cooldown 1d\)/m, "bead list --outdated says why" or diag $app->stdout, $app->stderr;

    $app->dir->child('cpanfile.snapshot')->remove;
    $app->cmd($bead, "install");
    is $app->exit_code, 0, "install without a cooldown" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Undated-2\.0$/m, "no cooldown: the latest, dated or not";
};

subtest 'nothing with a known date qualifies' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Undated', '2.0';\n");
    $app->cmd($bead, "install", "--cooldown", "1d");
    isnt $app->exit_code, 0, "fails";
    like $app->stdout . $app->stderr, qr/cooldown \(1d\)/, "the error names the cooldown" or diag $app->stdout, $app->stderr;
    unlike $app->stdout . $app->stderr, qr/Successfully installed Bead-Test-Undated-2\.0/, "2.0 isn't installed";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

subtest 'exempt' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Undated';\n");
    $app->cmd($bead, "install", "--cooldown", "1d", "--cooldown-exempt", "Bead::Test::Undated");
    is $app->exit_code, 0, "install --cooldown-exempt" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Undated-2\.0$/m, "an exempt module takes the undated release";

    # an exemption names the module or its dist
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->cmd($bead, "install", "--cooldown", "1d", "--cooldown-exempt", "Bead-Test-Undated");
    is $app->exit_code, 0, "install --cooldown-exempt DIST" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Undated-2\.0$/m, "the dist's name exempts its modules";
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->write_file('bead.toml', "[install]\ncooldown = \"1d\"\ncooldown-exempt = [\"Bead-Test-Undated\"]\n");
    $app->cmd($bead, "install");
    is $app->exit_code, 0, "bead.toml's cooldown-exempt, a dist name" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Undated-2\.0$/m, "exempts it too";
    # exact names only
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->cmd($bead, "install", "--cooldown-exempt", "Bead-Test");
    is $app->exit_code, 0, "a prefix of the dist's name" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Undated-1\.0$/m, "doesn't exempt it";

    # an entry that can't be a name is an error, not an exemption of nothing
    $app->write_file('bead.toml', "[install]\ncooldown = \"1d\"\ncooldown-exempt = [\"Bead-Test-Undated,Other\"]\n");
    $app->cmd($bead, "install");
    is $app->exit_code, 2, "a comma in a bead.toml entry";
    like $app->stderr, qr{\S+/bead\.toml:3: install\.cooldown-exempt entry "Bead-Test-Undated,Other": give one module or dist name per entry}, "names the file, the key and the entry";
    $app->dir->child('bead.toml')->remove;
    $app->cmd($bead, "install", "--cooldown", "1d", "--cooldown-exempt", "Bead::Test::Undated Other");
    is $app->exit_code, 2, "a space in --cooldown-exempt";
    is $app->stderr, "error: --cooldown-exempt: 'Bead::Test::Undated Other' isn't a module or dist name: separate names with commas (Foo,Bar)\n";
    {
        local $ENV{BEAD_COOLDOWN_EXEMPT} = "Bead::Test::Undated Other";
        $app->cmd($bead, "install", "--cooldown", "1d");
    }
    is $app->exit_code, 2, "and in BEAD_COOLDOWN_EXEMPT";
    like $app->stderr, qr/^error: BEAD_COOLDOWN_EXEMPT: 'Bead::Test::Undated Other' isn't a module or dist name/;
};

subtest 'bead cpanm' => sub {
    my $app = cli(clean => 1);
    $app->cmd($bead, "cpanm", "-v", "-n", "-L", "lib", "--mirror", $mirror, "--mirror-only", "--cooldown", "1d", "Bead::Test::Undated");
    is $app->exit_code, 0, "cpanm --cooldown" or diag $app->stdout, $app->stderr;
    like $app->stdout . $app->stderr, qr/Successfully installed Bead-Test-Undated-1\.0/, "the newest release with a known date";
    like $app->stdout . $app->stderr, qr/^Skipping Bead-Test-Undated-2\.0 for Bead::Test::Undated: its upload date isn't known yet \(cooldown 1d\); using Bead-Test-Undated-1\.0$/m, "says why" or diag $app->stdout, $app->stderr;
};

# a DarkPAN's releases aren't on MetaCPAN: no date, and no cooldown for them, as before
subtest 'a DarkPAN' => sub {
    my $dark = Bead::Test::Web->new;
    $dark->release('Bead-Test-Undated', '2.0', undated => 1);
    my $app = cli(clean => 1);
    (my $darkpan = $dark->mirror) =~ s{/cpan\.metacpan\.org$}{/darkpan};
    rename "$dark->{dir}/cpan.metacpan.org", "$dark->{dir}/darkpan" or die $!;
    $app->write_cpanfile("mirror '$darkpan';\nrequires 'Bead::Test::Undated';\n");
    $app->cmd($bead, "install", "--cooldown", "1d");
    is $app->exit_code, 0, "install --cooldown" or diag $app->stdout, $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Undated-2\.0$/m, "the DarkPAN's release";
};

done_testing;
