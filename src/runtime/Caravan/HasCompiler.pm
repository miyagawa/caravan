package Caravan::HasCompiler;
# Loaded by caravan's configure steps (Makefile.PL, Build.PL) through PERL5OPT, only once
# caravan has found that this perl can build XS (with ExtUtils::CBuilder, cached per perl).
# Many dists ask ExtUtils::HasCompiler the same question, often from a copy bundled in
# inc/, and each answer costs a compile and a link (~200ms). This answers the plain
# question at once. It claims ExtUtils/HasCompiler.pm in %INC, so a bundled copy isn't
# loaded; a call with arguments other than `quiet` goes to the real module.
$INC{'ExtUtils/HasCompiler.pm'} ||= __FILE__;

package ExtUtils::HasCompiler;
our $VERSION = '0.025';

my %ours = map { $_ => 1 } qw(can_compile_loadable_object can_compile_extension);

sub import {
    my $class = shift;
    my $caller = caller;
    no strict 'refs';
    for my $name (@_) {
        next unless $name =~ /^can_compile_/;
        *{"${caller}::$name"} = \&{"ExtUtils::HasCompiler::$name"};
    }
}

sub _real {
    my $name = shift;
    for my $dir (@INC) {
        next if ref $dir;
        my $file = "$dir/ExtUtils/HasCompiler.pm";
        $file = "./$file" unless $file =~ m{^/};
        next unless -f $file;
        no warnings 'redefine';
        local $INC{'ExtUtils/HasCompiler.pm'};
        do $file or next;
        no strict 'refs';
        return &{"ExtUtils::HasCompiler::$name"}(@_);
    }
    die "ExtUtils::HasCompiler isn't installed (caravan answers only the plain question)\n";
}

for my $name (qw(can_compile_loadable_object can_compile_extension can_compile_static_library)) {
    no strict 'refs';
    *{"ExtUtils::HasCompiler::$name"} = sub {
        my %args = @_;
        return 1 if $ours{$name} && !grep { $_ ne 'quiet' } keys %args;
        _real($name, @_);
    };
}

1;
