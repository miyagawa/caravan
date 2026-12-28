# caravan: distroprefs patches never wait for an answer. A -p0 context diff applies at -p0
# (its `*** 1,3 ****` hunk headers name no file), a patch that doesn't apply fails the build
# at once instead of patch asking "File to patch:", and a recipe whose depends are all
# configure-phase still has them in the snapshot.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);

plan skip_all => "no patch" unless Caravan::Test::which("patch");

my $caravan = Caravan::Test::caravan_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

my $unpatched = sub {
    my $pkg = shift;
    qq{use ExtUtils::MakeMaker;\ndie "unpatched\\n";\nWriteMakefile(NAME => "$pkg", VERSION => "1");\n};
};
my %dists = (
    'Caravan-Test-PrefCtx-1' => {
        'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::PrefCtx", VERSION => "1");\n},
        'lib/Caravan/Test/PrefCtx.pm' => qq{package Caravan::Test::PrefCtx;\nour \$VERSION = "1";\nour \$PATCHED = 0;\n1;\n},
    },
    'Caravan-Test-PrefBad-1' => {
        'Makefile.PL' => $unpatched->("Caravan::Test::PrefBad"),
        'lib/Caravan/Test/PrefBad.pm' => qq{package Caravan::Test::PrefBad;\nour \$VERSION = "1";\n1;\n},
    },
    'Caravan-Test-PrefCfg-1' => {
        'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::PrefCfg", VERSION => "1");\n},
        'lib/Caravan/Test/PrefCfg.pm' => qq{package Caravan::Test::PrefCfg;\nour \$VERSION = "1";\n1;\n},
    },
    'Caravan-Test-PrefCfgDep-1' => {
        'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::PrefCfgDep", VERSION => "1");\n},
        'lib/Caravan/Test/PrefCfgDep.pm' => qq{package Caravan::Test::PrefCfgDep;\nour \$VERSION = "1";\n1;\n},
    },
);

my $mirror = $dir->child('mirror');
my $authors = $mirror->child('authors/id/L/LO/LOCAL');
$authors->mkpath;
my @rows;
for my $name (sort keys %dists) {
    my $files = $dists{$name};
    my $tar = Archive::Tar->new;
    $tar->add_data("$name/$_", $files->{$_}) for sort keys %$files;
    $tar->write($authors->child("$name.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;
    (my $pkg = $name) =~ s/-1$//;
    $pkg =~ s/-/::/g;
    push @rows, [ $pkg, 1, "L/LO/LOCAL/$name.tar.gz" ];
}
my $index = "File: 02packages.details.txt\nLine-Count: " . @rows . "\n\n" . join("", map { sprintf "%-40s %s  %s\n", @$_ } @rows);
$mirror->child('modules')->mkpath;
gzip \$index => $mirror->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;

my $prefs = $dir->child('cpan/prefs');
$prefs->mkpath;
$prefs->child('p.yml')->spew(<<'YML');
---
match:
  distribution: "^LOCAL/Caravan-Test-PrefCtx-"
patches:
  - ctx.patch
---
match:
  distribution: "^LOCAL/Caravan-Test-PrefBad-"
patches:
  - bad.patch
---
match:
  distribution: "^LOCAL/Caravan-Test-PrefCfg-"
depends:
  configure_requires:
    Caravan::Test::PrefCfgDep: 1
YML
$prefs->child('ctx.patch')->spew(<<'PATCH');
*** lib/Caravan/Test/PrefCtx.pm	2026-01-01 00:00:00
--- lib/Caravan/Test/PrefCtx.pm	2026-01-01 00:00:01
***************
*** 1,4 ****
  package Caravan::Test::PrefCtx;
  our $VERSION = "1";
! our $PATCHED = 0;
  1;
--- 1,4 ----
  package Caravan::Test::PrefCtx;
  our $VERSION = "1";
! our $PATCHED = 1;
  1;
PATCH
# a file the dist doesn't have: patch would ask which file to patch
$prefs->child('bad.patch')->spew(<<'PATCH');
--- lib/Caravan/Test/Missing.pm
+++ lib/Caravan/Test/Missing.pm
@@ -1 +1 @@
-old
+new
PATCH
$ENV{CARAVAN_DISTROPREFS} = "$prefs";

my $out = sub { $app->stdout . $app->stderr };
# a hang is a failure, not a stuck suite
my @caravan = ($^X, "-e", 'alarm 120; exec @ARGV or die', $caravan);

$app->write_cpanfile(<<"CF");
mirror 'file://$mirror';
requires 'Caravan::Test::PrefCtx';
CF
$app->cmd_ok(@caravan, "install");
# at -p1 it would patch Caravan/Test/PrefCtx.pm, which isn't there
$app->run_ok("exec", "perl", "-MCaravan::Test::PrefCtx", "-e", 'print $Caravan::Test::PrefCtx::PATCHED');
is $app->stdout, "1", "the context diff applied";

$app->write_cpanfile(<<"CF");
mirror 'file://$mirror';
requires 'Caravan::Test::PrefBad';
CF
my $t = time;
$app->cmd(@caravan, "install");
isnt $app->exit_code, 0, "a patch that doesn't apply fails the build";
cmp_ok time - $t, '<', 60, "at once: patch asks nothing";
like $out->(), qr/Could not apply patch '.*bad\.patch'/ or diag $out->();

$app->write_cpanfile(<<"CF");
mirror 'file://$mirror';
requires 'Caravan::Test::PrefCfg';
CF
$app->cmd_ok(@caravan, "install");
like $dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-PrefCfg-1\n(?:    .*\n)*?      Caravan::Test::PrefCfgDep 1\n/m, "configure-only depends are in the snapshot, at the recipe's version";

done_testing;
