# A bare word is a module even when a file in the current directory has its name (a
# `strict` file, or a `digest` command on a case-insensitive disk): only a path or an
# archive name (Foo-1.0.tar.gz) is a local file (cpanminus #641, cpm #217, #252)
use strict;
use Test::More;
use Cwd ();
use Bead::Test;

my $bead = Bead::Test::bead_bin();
my $home = Bead::Test::tempdir();
local $ENV{BEAD_HOME} = "$home/bead";
local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
delete local $ENV{PERL_CPANM_OPT};

# a darkpan with Bead_Bare-0.01
my $src = "$home/src/Bead_Bare-0.01";
system("mkdir", "-p", $src, "$home/dp/authors/id/B/BE/BEAD", "$home/dp/modules", "$home/cwd") == 0 or die;
open my $mf, ">", "$src/Makefile.PL" or die;
print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Bead_Bare', VERSION => '0.01');\n";
close $mf;
open my $pm, ">", "$src/Bead_Bare.pm" or die;
print $pm "package Bead_Bare; our \$VERSION = '0.01'; 1;\n";
close $pm;
system("tar", "czf", "$home/dp/authors/id/B/BE/BEAD/Bead_Bare-0.01.tar.gz", "-C", "$home/src", "Bead_Bare-0.01") == 0 or die;
open my $idx, "|-", "gzip > $home/dp/modules/02packages.details.txt.gz" or die;
print $idx "File: 02packages.details.txt\nLine-Count: 1\n\nBead_Bare 0.01 B/BE/BEAD/Bead_Bare-0.01.tar.gz\n";
close $idx;

# the current directory has a file named like the module, and the archive
my $cwd = Cwd::getcwd();
chdir "$home/cwd" or die;
open my $f, ">", "Bead_Bare" or die; print $f "not an archive\n"; close $f;
system("cp", "$home/dp/authors/id/B/BE/BEAD/Bead_Bare-0.01.tar.gz", ".") == 0 or die;

my $out = `$bead cpanm -n -L $home/c --from file://$home/dp Bead_Bare 2>&1`;
is $?, 0, "bead cpanm: the module" or diag $out;
like `cat $home/c/lib/perl5/*/.meta/Bead_Bare-0.01/install.json`, qr{"pathname"\s*:\s*"B/BE/BEAD/Bead_Bare-0\.01\.tar\.gz"}, "from the index";

$out = `$bead lib install --default-index file://$home/dp -L $home/l Bead_Bare 2>&1`;
is $?, 0, "bead lib install: the module" or diag $out;
ok -f "$home/l/lib/perl5/Bead_Bare.pm";

$out = `$bead cpanm -n -L $home/a --mirror-only --mirror file://$home/nowhere Bead_Bare-0.01.tar.gz 2>&1`;
is $?, 0, "an archive name is still a file" or diag $out;
ok -f "$home/a/lib/perl5/Bead_Bare.pm", "installed from it, with no index to look it up in";

chdir $cwd;
done_testing;
