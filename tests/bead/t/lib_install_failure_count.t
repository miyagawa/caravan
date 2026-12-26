# bead: `bead lib install` counts the dists that went into the lib, not those that were to:
# a dist whose install fails isn't in "Installed N dists", and the end says how many failed
# (PER-205)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli();
my $dir = $app->dir;

my $dist = sub {
    my($name, $makefile_extra) = @_;
    (my $pkg = $name) =~ s/-/::/g;
    (my $pm = "lib/$pkg.pm") =~ s{::}{/}g;
    my $root = $dir->child("build/$name-0.01");
    $root->child($pm)->parent->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker;\nWriteMakefile(NAME => "$pkg", VERSION => "0.01");\n$makefile_extra});
    $root->child($pm)->spew(qq{package $pkg;\nour \$VERSION = "0.01";\n1;\n});
    system("tar", "-C", $dir->child('build'), "-czf", $dir->child("$name-0.01.tar.gz"), "$name-0.01") == 0 or die;
    $dir->child("$name-0.01.tar.gz")->stringify;
};
# its `make install` fails; its build doesn't
my $bad = $dist->('Bead-Test-NoInstall', <<'PL');
sub MY::install { "install ::\n\t\$(NOECHO) \$(ABSPERLRUN) -e 'die qq{this install fails\\n}'\n" }
PL
my $good = $dist->('Bead-Test-Installs', '');

$app->cmd($bead, "lib", "install", "--use-install-command", "-L", "only-bad", $bad);
isnt $app->exit_code, 0, "the install fails";
like $app->stderr, qr/^error: Installing Bead-Test-NoInstall-0\.01 into .*only-bad failed/m, "naming the dist" or diag $app->stderr;
unlike $app->stderr, qr/^Installed \d+ dist/m, "no dist counted as installed";
like $app->stderr, qr/^error: 1 of 1 dist failed to install into .*only-bad$/m, "the failure summary";

$app->cmd($bead, "lib", "install", "--use-install-command", "-L", "both", $bad, $good);
isnt $app->exit_code, 0, "one of two fails";
like $app->stderr, qr/^Installed 1 dist into .*both \(perl 5\.\d+\.\d+\)$/m, "only the one installed counted" or diag $app->stderr;
like $app->stderr, qr/^error: 1 of 2 dists failed to install into .*both$/m, "and the failure";
ok $dir->child('both/lib/perl5/Bead/Test/Installs.pm')->exists, "the good one is there";

done_testing;
