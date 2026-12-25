# bead: with --sudo, .meta/<dist> is installed under sudo with ExtUtils::Install, as Menlo's
# save_meta does; bead wrote it itself, which into a root-owned lib failed without a word
# (PER-103). A fake sudo on PATH records what it ran.
use strict;
use Test::More;
use Config;
use File::Temp qw(tempdir);
use Bead::Test;
use Bead::Test::Cpanm;

plan skip_all => "bead only" unless Bead::Test::is_bead();

my $bin = tempdir(CLEANUP => 1);
my $log = "$bin/sudo.log";
open my $fh, ">", "$bin/sudo" or die $!;
print $fh qq{#!/bin/sh\necho "\$*" >> '$log'\nexec "\$@"\n};
close $fh;
chmod 0755, "$bin/sudo";

my $local_lib = "$ENV{PERL_CPANM_HOME}/perl5";
{
    local $ENV{PATH} = "$bin:$ENV{PATH}";
    run_L "--sudo", "MIYAGAWA/Hash-MultiValue-0.10.tar.gz";
}

my $meta = "$local_lib/lib/perl5/$Config{archname}/.meta/Hash-MultiValue-0.10";
ok -e "$meta/install.json", "install.json";
ok -e "$meta/MYMETA.json", "MYMETA.json";

my $ran = do { open my $in, "<", $log or die "$log: $!"; local $/; <$in> };
like $ran, qr/ExtUtils::Install=install .*\Q$meta\E$/m, ".meta is installed under sudo";
like $ran, qr/^make install/m, "and so is the dist";

done_testing;
