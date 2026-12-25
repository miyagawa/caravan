# bead: distroprefs patches never wait for an answer. A -p0 context diff applies at -p0
# (its `*** 1,3 ****` hunk headers name no file), a patch that doesn't apply fails the build
# at once instead of patch asking "File to patch:", and a recipe whose depends are all
# configure-phase still has them in the snapshot.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);

plan skip_all => "bead only" unless Bead::XT::is_bead();
plan skip_all => "no patch" unless Bead::XT::which("patch");

my $bead = Bead::XT::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

my $unpatched = sub {
    my $pkg = shift;
    qq{use ExtUtils::MakeMaker;\ndie "unpatched\\n";\nWriteMakefile(NAME => "$pkg", VERSION => "1");\n};
};
my %dists = (
    'Bead-XT-PrefCtx-1' => {
        'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::XT::PrefCtx", VERSION => "1");\n},
        'lib/Bead/XT/PrefCtx.pm' => qq{package Bead::XT::PrefCtx;\nour \$VERSION = "1";\nour \$PATCHED = 0;\n1;\n},
    },
    'Bead-XT-PrefBad-1' => {
        'Makefile.PL' => $unpatched->("Bead::XT::PrefBad"),
        'lib/Bead/XT/PrefBad.pm' => qq{package Bead::XT::PrefBad;\nour \$VERSION = "1";\n1;\n},
    },
    'Bead-XT-PrefCfg-1' => {
        'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::XT::PrefCfg", VERSION => "1");\n},
        'lib/Bead/XT/PrefCfg.pm' => qq{package Bead::XT::PrefCfg;\nour \$VERSION = "1";\n1;\n},
    },
    'Bead-XT-PrefCfgDep-1' => {
        'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::XT::PrefCfgDep", VERSION => "1");\n},
        'lib/Bead/XT/PrefCfgDep.pm' => qq{package Bead::XT::PrefCfgDep;\nour \$VERSION = "1";\n1;\n},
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
  distribution: "^LOCAL/Bead-XT-PrefCtx-"
patches:
  - ctx.patch
---
match:
  distribution: "^LOCAL/Bead-XT-PrefBad-"
patches:
  - bad.patch
---
match:
  distribution: "^LOCAL/Bead-XT-PrefCfg-"
depends:
  configure_requires:
    Bead::XT::PrefCfgDep: 1
YML
$prefs->child('ctx.patch')->spew(<<'PATCH');
*** lib/Bead/XT/PrefCtx.pm	2026-01-01 00:00:00
--- lib/Bead/XT/PrefCtx.pm	2026-01-01 00:00:01
***************
*** 1,4 ****
  package Bead::XT::PrefCtx;
  our $VERSION = "1";
! our $PATCHED = 0;
  1;
--- 1,4 ----
  package Bead::XT::PrefCtx;
  our $VERSION = "1";
! our $PATCHED = 1;
  1;
PATCH
# a file the dist doesn't have: patch would ask which file to patch
$prefs->child('bad.patch')->spew(<<'PATCH');
--- lib/Bead/XT/Missing.pm
+++ lib/Bead/XT/Missing.pm
@@ -1 +1 @@
-old
+new
PATCH
$ENV{BEAD_DISTROPREFS} = "$prefs";

my $out = sub { $app->stdout . $app->stderr };
# a hang is a failure, not a stuck suite
my @bead = ($^X, "-e", 'alarm 120; exec @ARGV or die', $bead);

$app->write_cpanfile(<<"CF");
mirror 'file://$mirror';
requires 'Bead::XT::PrefCtx';
CF
$app->cmd_ok(@bead, "install");
# at -p1 it would patch Bead/XT/PrefCtx.pm, which isn't there
$app->cmd_ok($bead, "exec", "perl", "-MBead::XT::PrefCtx", "-e", 'print $Bead::XT::PrefCtx::PATCHED');
is $app->stdout, "1", "the context diff applied";

$app->write_cpanfile(<<"CF");
mirror 'file://$mirror';
requires 'Bead::XT::PrefBad';
CF
my $t = time;
$app->cmd(@bead, "install");
isnt $app->exit_code, 0, "a patch that doesn't apply fails the build";
cmp_ok time - $t, '<', 60, "at once: patch asks nothing";
like $out->(), qr/Could not apply patch '.*bad\.patch'/ or diag $out->();

$app->write_cpanfile(<<"CF");
mirror 'file://$mirror';
requires 'Bead::XT::PrefCfg';
CF
$app->cmd_ok(@bead, "install");
like $dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-XT-PrefCfg-1\n(?:    .*\n)*?      Bead::XT::PrefCfgDep 1\n/m, "configure-only depends are in the snapshot, at the recipe's version";

done_testing;
