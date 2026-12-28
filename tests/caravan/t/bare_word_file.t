# A bare word is a module even when a file in the current directory has its name (a
# `strict` file, or a `digest` command on a case-insensitive disk): only a path or an
# archive name (Foo-1.0.tar.gz) is a local file (cpanminus #641, cpm #217, #252)
use strict;
use Test::More;
use Cwd ();
use Caravan::Test;

my $caravan = Caravan::Test::caravan_bin();
my $home = Caravan::Test::tempdir();
local $ENV{CARAVAN_HOME} = "$home/caravan";
local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
delete local $ENV{PERL_CPANM_OPT};

# a darkpan with Caravan_Bare-0.01
my $src = "$home/src/Caravan_Bare-0.01";
system("mkdir", "-p", $src, "$home/dp/authors/id/C/CA/CARAVAN", "$home/dp/modules", "$home/cwd") == 0 or die;
open my $mf, ">", "$src/Makefile.PL" or die;
print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Caravan_Bare', VERSION => '0.01');\n";
close $mf;
open my $pm, ">", "$src/Caravan_Bare.pm" or die;
print $pm "package Caravan_Bare; our \$VERSION = '0.01'; 1;\n";
close $pm;
system("tar", "czf", "$home/dp/authors/id/C/CA/CARAVAN/Caravan_Bare-0.01.tar.gz", "-C", "$home/src", "Caravan_Bare-0.01") == 0 or die;
open my $idx, "|-", "gzip > $home/dp/modules/02packages.details.txt.gz" or die;
print $idx "File: 02packages.details.txt\nLine-Count: 1\n\nCaravan_Bare 0.01 C/CA/CARAVAN/Caravan_Bare-0.01.tar.gz\n";
close $idx;

# the current directory has a file named like the module, and the archive
my $cwd = Cwd::getcwd();
chdir "$home/cwd" or die;
open my $f, ">", "Caravan_Bare" or die; print $f "not an archive\n"; close $f;
system("cp", "$home/dp/authors/id/C/CA/CARAVAN/Caravan_Bare-0.01.tar.gz", ".") == 0 or die;

my $out = `$caravan cpanm -n -L $home/c --from file://$home/dp Caravan_Bare 2>&1`;
is $?, 0, "caravan cpanm: the module" or diag $out;
like `cat $home/c/lib/perl5/*/.meta/Caravan_Bare-0.01/install.json`, qr{"pathname"\s*:\s*"C/CA/CARAVAN/Caravan_Bare-0\.01\.tar\.gz"}, "from the index";

$out = `$caravan lib install --default-index file://$home/dp -L $home/l Caravan_Bare 2>&1`;
is $?, 0, "caravan lib install: the module" or diag $out;
ok -f "$home/l/lib/perl5/Caravan_Bare.pm";

$out = `$caravan cpanm -n -L $home/a --mirror-only --mirror file://$home/nowhere Caravan_Bare-0.01.tar.gz 2>&1`;
is $?, 0, "an archive name is still a file" or diag $out;
ok -f "$home/a/lib/perl5/Caravan_Bare.pm", "installed from it, with no index to look it up in";

chdir $cwd;
done_testing;
