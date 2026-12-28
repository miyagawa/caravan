# caravan: a prereq is the dist's own, and left out, only when the dist has that package's .pm
# file. A dist that adds to another dist's package in one of its own files (AppConfig-MyFile's
# MyFile.pm has `package AppConfig;`, and requires AppConfig) still gets that dist installed.
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;

my $caravan = Caravan::Test::caravan_bin();
my $home = Caravan::Test::tempdir();
local $ENV{CARAVAN_HOME} = "$home/caravan";
local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
delete local $ENV{PERL_CPANM_OPT};

my $dir = File::Temp::tempdir(CLEANUP => 1);
mkdir "$dir/lib";
open my $pm, ">", "$dir/lib/Caravan_PatchesOther.pm" or die;
print $pm <<'PM';
package Caravan_PatchesOther;
our $VERSION = '0.01';
use Try::Tiny;

package Try::Tiny;
sub caravan_patched { 1 }

1;
PM
close $pm;
open my $mf, ">", "$dir/Makefile.PL" or die;
print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Caravan_PatchesOther', VERSION => '0.01', PREREQ_PM => { 'Try::Tiny' => 0 });\n";
close $mf;

my $out = `$caravan lib install -L $home/l $dir 2>&1`;
is $?, 0, "it installs" or diag $out;
ok -e "$home/l/lib/perl5/Caravan_PatchesOther.pm", "the dist";
ok -e "$home/l/lib/perl5/Try/Tiny.pm", "and the dist whose package it adds to";
unlike $out, qr/specifies its own modules/;

done_testing;
