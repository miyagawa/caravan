# -U asks "Are you sure you want to uninstall Foo? [y]" (without -f) and keeps the
# module when the answer is n
use strict;
use Test::More;
use Bead::Test::Cpanm;

my $lib = "$ENV{PERL_CPANM_HOME}/perl5";
run_L './testdist/Foo-MakeMaker';
my ($pm) = grep -f, "$lib/lib/perl5/Foo.pm", glob("$lib/lib/perl5/*/Foo.pm");
ok $pm, "Foo is installed" or BAIL_OUT("no Foo.pm in $lib");

my $answer = "$ENV{PERL_CPANM_HOME}/answer";
open my $fh, '>', $answer or die $!;
print $fh "n\n";
close $fh;

open my $saved, '<&', \*STDIN or die $!;
open STDIN, '<', $answer or die $!;
my ($out, $err, $exit) = do { local $ENV{NODIAG} = 1; run_L '--no-quiet', '--uninstall', 'Foo' };
open STDIN, '<&', $saved or die $!;

like "$out$err", qr/Are you sure you want to uninstall Foo\?/, "asks before removing";
ok -f $pm, "answered n: $pm is still there";
isnt $exit, 0, "and the run fails";

# an answer that isn't text is not a yes
open $fh, '>:raw', $answer or die $!;
print $fh "\xff\xfe\n";
close $fh;
open STDIN, '<', $answer or die $!;
($out, $err, $exit) = do { local $ENV{NODIAG} = 1; run_L '--no-quiet', '--uninstall', 'Foo' };
open STDIN, '<&', $saved or die $!;
ok -f $pm, "answered with bytes that aren't UTF-8: $pm is still there";
isnt $exit, 0, "and the run fails";

done_testing;
